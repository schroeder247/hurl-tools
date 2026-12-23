//! Completion.

mod json_body;
mod url;
mod words;

use crate::context::{
    find_current_entry_method, find_current_entry_url, get_completion_context, CompletionContext,
};
use crate::text::byte_col;
use crate::vocabulary::{
    ACCEPT_ENCODINGS, ACCEPT_LANGUAGES, AUTH_SCHEMES, CACHE_CONTROLS, CERTIFICATE_ATTRIBUTES,
    CONNECTION_VALUES, CONTENT_DISPOSITIONS, CONTENT_TYPES, COOKIE_ATTRIBUTES,
};
use crate::{log, payloads, query_params, script_hooks, settings_file, spec, HurlLanguageServer};
use std::path::Path;
use tower_lsp::jsonrpc::Result;
use tower_lsp::lsp_types::*;
use url::ONLY_BRACES;

fn item(
    label: impl Into<String>,
    kind: CompletionItemKind,
    detail: impl Into<String>,
) -> CompletionItem {
    CompletionItem {
        label: label.into(),
        kind: Some(kind),
        detail: Some(detail.into()),
        ..Default::default()
    }
}

fn snippet(
    label: impl Into<String>,
    detail: impl Into<String>,
    text: impl Into<String>,
) -> CompletionItem {
    CompletionItem {
        insert_text: Some(text.into()),
        insert_text_format: Some(InsertTextFormat::SNIPPET),
        ..item(label, CompletionItemKind::SNIPPET, detail)
    }
}

fn edit(range: Range, new_text: impl Into<String>) -> Option<CompletionTextEdit> {
    Some(CompletionTextEdit::Edit(TextEdit {
        range,
        new_text: new_text.into(),
    }))
}

fn on_line(line: u32, start: u32, end: u32) -> Range {
    Range::new(Position::new(line, start), Position::new(line, end))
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

/// Makes accepting a `{{variable}}` completion write exactly one `{{name}}`: the edit
/// replaces what was typed from the `{{` (or the partial name) up to the cursor, plus a
/// closing `}}` the editor auto-inserted after it. Without this, accepting `{{host}}`
/// after typing `{{ho` gave `{{{{host}}`, and after an auto-closed `{{}}` gave
/// `{{host}}}}`.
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

    /// Functions and variables, replacing the `braces` typed before the cursor.
    async fn variable_items(
        &self,
        uri: &Url,
        position: Position,
        braces: u32,
    ) -> Vec<CompletionItem> {
        let range = Range {
            start: Position::new(position.line, position.character.saturating_sub(braces)),
            end: position,
        };
        let vars = self.get_variables(uri).await;
        let functions = spec::FUNCTIONS.iter().map(|f| CompletionItem {
            documentation: Some(Documentation::MarkupContent(MarkupContent {
                kind: MarkupKind::Markdown,
                value: spec::function_markdown(f),
            })),
            text_edit: edit(range, format!("{{{{{}}}}}", f.name)),
            ..item(f.name, CompletionItemKind::FUNCTION, f.summary)
        });
        let variables = vars.iter().map(|(name, info)| CompletionItem {
            text_edit: edit(range, format!("{{{{{name}}}}}")),
            ..item(
                name,
                CompletionItemKind::VARIABLE,
                Self::format_var_detail(info),
            )
        });
        functions.chain(variables).collect()
    }

    /// Each variable as `{{name}}`.
    async fn variable_references(&self, uri: &Url) -> Vec<CompletionItem> {
        self.get_variables(uri)
            .await
            .iter()
            .map(|(name, info)| {
                item(
                    format!("{{{{{name}}}}}"),
                    CompletionItemKind::VARIABLE,
                    Self::format_var_detail(info),
                )
            })
            .collect()
    }

    /// Files for `file,`, relative to where Hurl resolves them; example names if there are
    /// none.
    fn body_file_items(&self, uri: &Url) -> Vec<CompletionItem> {
        let file = |path: &str, detail: &str| CompletionItem {
            insert_text: Some(format!("{path};")),
            ..item(path, CompletionItemKind::FILE, detail)
        };
        let paths = self
            .file_root_for(uri)
            .map(|root| body_file_candidates(&root))
            .unwrap_or_default();
        if paths.is_empty() {
            return vec![
                file("data.json", "JSON file body"),
                file("request.xml", "XML file body"),
                file("payload.bin", "Binary file body"),
                file("body.txt", "Text file body"),
            ];
        }
        paths.iter().map(|path| file(path, "File body")).collect()
    }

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
        let kind = CompletionItemKind::VALUE;
        let mut items = match context {
            CompletionContext::LineStart => words::line_start(),
            CompletionContext::MethodUrl => {
                self.url_items(uri, &content, position, by_character).await
            }
            CompletionContext::HttpVersion => words::http_version(),
            CompletionContext::Section => words::section(&content, position),
            CompletionContext::HttpStatus => words::http_status(),
            CompletionContext::AfterRequest => words::after_request(),
            CompletionContext::AfterResponse => words::after_response(),
            CompletionContext::InAsserts | CompletionContext::AfterQuery => {
                words::section_line(&content, position, words::Line::Assert)
            }
            CompletionContext::InCaptures => {
                words::section_line(&content, position, words::Line::Capture)
            }
            CompletionContext::InOptions => {
                words::section_line(&content, position, words::Line::Option)
            }
            CompletionContext::InHeaders => words::in_headers(&content, position),
            CompletionContext::ContentTypeValue => words::described(CONTENT_TYPES, kind),
            CompletionContext::AcceptEncodingValue => words::described(ACCEPT_ENCODINGS, kind),
            CompletionContext::CacheControlValue => words::described(CACHE_CONTROLS, kind),
            CompletionContext::AuthorizationValue => words::described(AUTH_SCHEMES, kind),
            CompletionContext::ConnectionValue => words::described(CONNECTION_VALUES, kind),
            CompletionContext::AcceptLanguageValue => words::described(ACCEPT_LANGUAGES, kind),
            CompletionContext::ContentDispositionValue => {
                words::described(CONTENT_DISPOSITIONS, kind)
            }
            CompletionContext::CookieAttribute => {
                words::described(COOKIE_ATTRIBUTES, CompletionItemKind::PROPERTY)
            }
            CompletionContext::CertificateAttribute => words::quoted(CERTIFICATE_ATTRIBUTES),
            CompletionContext::VariableAfterSingleBrace => {
                self.variable_items(uri, position, 1).await
            }
            CompletionContext::VariableAfterDoubleBrace => {
                self.variable_items(uri, position, 2).await
            }
            CompletionContext::InQueryParams => {
                let lines: Vec<&str> = content.lines().collect();
                let mut items = self.query_param_completions(uri, &lines, position);
                items.extend(self.variable_references(uri).await);
                items
            }
            CompletionContext::InFormParams | CompletionContext::InMultipart => {
                let lines: Vec<&str> = content.lines().collect();
                let multipart = matches!(context, CompletionContext::InMultipart);
                let mut items = self.form_field_completions(uri, &lines, position, multipart);
                items.extend(self.variable_references(uri).await);
                items
            }
            CompletionContext::InBasicAuth | CompletionContext::InCookies => {
                self.variable_references(uri).await
            }
            // base64, and hex, take inline bytes: nothing to suggest.
            CompletionContext::InlineBytes => Vec::new(),
            CompletionContext::FileBody => self.body_file_items(uri),
            CompletionContext::JsonBody => self.json_body_items(uri, &content, position),
            CompletionContext::JsonBodyStart => self.json_body_start_items(uri, &content, position),
            CompletionContext::XmlBody => words::xml_body(),
            CompletionContext::XmlBodyStart => words::xml_body_start(position),
            CompletionContext::RawStringBody => words::raw_string_body(),
            CompletionContext::General => {
                // `{{` can't start a line.
                let line = content.lines().nth(position.line as usize).unwrap_or("");
                if line.trim().starts_with("{{") {
                    Vec::new()
                } else {
                    self.variable_references(uri).await
                }
            }
        };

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
