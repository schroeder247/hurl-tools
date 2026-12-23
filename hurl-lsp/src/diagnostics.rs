//! Problems in a file: syntax, bodies against their schema, and lint.

use crate::code_lens::hook_comment_above;
use crate::text::{utf16_col, VAR_REGEX};
use crate::variables::VariableInfo;
use crate::{payloads, query_params, script_hooks, settings_file, spec, HurlLanguageServer};
use hurl_core::parser;
use hurl_core::types::ToSource;
use hurl_project::requests::{begun_request_lines as request_starts, METHODS};
use quick_xml::events::Event;
use quick_xml::Reader;
use std::collections::HashMap;
use std::path::Path;
use tower_lsp::lsp_types::*;
use tower_lsp::{LanguageServer, LspService};

fn needs_query_encoding(value: &str) -> bool {
    value
        .chars()
        .any(|c| !c.is_ascii() || c.is_ascii_whitespace() || "'\"#&+%<>`{}|\\^[]".contains(c))
}

/// Warns about `{{var}}` in a request line's inline query string when the variable's known
/// value needs encoding: Hurl inserts it as-is and curl rejects the URL ("Malformed input").
/// `[Query]` encodes values, so the client offers "Move query parameters to [Query]".
fn inline_query_diagnostics(
    lines: &[&str],
    workspace_vars: &HashMap<String, VariableInfo>,
) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for line_num in request_starts(lines) {
        let line = lines[line_num];
        let Some(q) = line.find('?') else { continue };
        for cap in VAR_REGEX.captures_iter(&line[q..]) {
            let name = &cap[1];
            let Some(value) = workspace_vars
                .get(name)
                .and_then(|v| v.effective())
                .map(|l| l.value.as_str())
            else {
                continue;
            };
            // A capture's value is known only at run time.
            if value == "<captured>" || !needs_query_encoding(value) {
                continue;
            }
            let m = cap.get(0).expect("whole match");
            out.push(Diagnostic {
                range: Range {
                    start: Position {
                        line: line_num as u32,
                        character: (q + m.start()) as u32,
                    },
                    end: Position {
                        line: line_num as u32,
                        character: (q + m.end()) as u32,
                    },
                },
                severity: Some(DiagnosticSeverity::WARNING),
                source: Some("hurl-lsp".to_string()),
                code: Some(NumberOrString::String("L006".to_string())),
                message: format!(
                    "`{{{{{name}}}}}` is {value:?}, which a URL can't carry as-is: the request \
                     will fail with \"URL rejected: Malformed input\". Move the query \
                     parameters to [Query], which encodes them."
                ),
                ..Default::default()
            });
        }
    }
    out
}

/// Validate XML syntax (well-formedness)
/// Warnings for `{{...}}` in an XML body, which Hurl sends unfilled. `first_line` is the
/// body's 0-based line; each line of the body is looked up in `lines` for the column.
fn xml_template_hints(xml: &str, first_line: usize, lines: &[&str]) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for (i, body_line) in xml.lines().enumerate() {
        if !body_line.contains("{{") {
            continue;
        }
        let line = first_line + i;
        let text = lines.get(line).copied().unwrap_or(body_line);
        let Some(start) = text.find("{{") else {
            continue;
        };
        let end = text[start..]
            .find("}}")
            .map_or(text.len(), |e| start + e + 2);
        let col = |b: usize| text[..b].encode_utf16().count() as u32;
        out.push(Diagnostic {
            range: Range {
                start: Position {
                    line: line as u32,
                    character: col(start),
                },
                end: Position {
                    line: line as u32,
                    character: col(end),
                },
            },
            severity: Some(DiagnosticSeverity::WARNING),
            source: Some("hurl-xml".to_string()),
            code: Some(NumberOrString::String("X002".to_string())),
            message: "Hurl sends an XML body as written, so {{variables}} here are not filled \
                      in. Put the XML in a ```xml multiline string to use variables."
                .to_string(),
            ..Default::default()
        });
    }
    out
}

fn validate_xml_syntax(xml: &str) -> std::result::Result<(), String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("at position {}: {}", reader.error_position(), e)),
            _ => {}
        }
        buf.clear();
    }
    Ok(())
}

/// Runs the language server over stdio.
/// The language server's diagnostics for `content`, read as the file `path` in a workspace
/// whose folder is `root` (variables, schemas, hooks and cached results all apply). For
/// tools that check text without an editor, such as `hurl-tools mcp`. Each finding is
/// `{line, column, endLine, endColumn, severity, message, source}`, lines and columns 1-based.
pub async fn diagnose(root: &Path, path: &Path, content: &str) -> Vec<serde_json::Value> {
    use futures::StreamExt;
    let (service, socket) = LspService::new(HurlLanguageServer::new);
    // Nothing reads what the server would send an editor: drain it.
    let drain = tokio::spawn(async move {
        let mut socket = socket;
        while socket.next().await.is_some() {}
    });
    let server = service.inner();
    let Ok(root_uri) = Url::from_directory_path(root) else {
        return Vec::new();
    };
    let Ok(uri) = Url::from_file_path(path) else {
        return Vec::new();
    };
    #[allow(deprecated)]
    let params = InitializeParams {
        root_uri: Some(root_uri.clone()),
        workspace_folders: Some(vec![WorkspaceFolder {
            uri: root_uri,
            name: "project".into(),
        }]),
        ..Default::default()
    };
    let _ = server.initialize(params).await;
    let found = server.get_diagnostics(&uri, content).await;
    drop(service);
    drain.abort();
    found
        .into_iter()
        .map(|d| {
            let severity = match d.severity {
                Some(DiagnosticSeverity::ERROR) => "error",
                Some(DiagnosticSeverity::WARNING) => "warning",
                Some(DiagnosticSeverity::INFORMATION) => "info",
                _ => "hint",
            };
            serde_json::json!({
                "line": d.range.start.line + 1,
                "column": d.range.start.character + 1,
                "endLine": d.range.end.line + 1,
                "endColumn": d.range.end.character + 1,
                "severity": severity,
                "message": d.message,
                "source": d.source,
            })
        })
        .collect()
}

impl HurlLanguageServer {
    /// Validate JSON and XML bodies for syntax and against schemas
    fn validate_bodies(
        &self,
        hurl_file: &hurl_core::ast::HurlFile,
        workspace_root: &Path,
        lines: &[&str],
    ) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();

        // Load schemas for this workspace
        let root_key = workspace_root.to_string_lossy().to_string();
        let schemas = self
            .schemas
            .entry(root_key.clone())
            .or_insert_with(|| self.load_schemas(workspace_root));

        for entry in &hurl_file.entries {
            let request = &entry.request;

            // Get URL and method from request
            let url = request.url.to_source().to_string();
            let method = request.method.to_string();

            // Get Content-Type from headers
            let content_type = request
                .headers
                .iter()
                .find(|h| {
                    h.key
                        .to_source()
                        .to_string()
                        .eq_ignore_ascii_case("content-type")
                })
                .map(|h| h.value.to_source().to_string());

            // [Query] against the operation's parameters in the synced API description.
            let ops = query_params::operations(workspace_root);
            if let Some(op) = query_params::match_operation(&ops, &method, &url) {
                let request_line = request.source_info.start.line.saturating_sub(1) as u32;
                let section_line = request
                    .sections
                    .iter()
                    .find(|s| matches!(s.value, hurl_core::ast::SectionValue::QueryParams(..)))
                    .map(|s| s.source_info.start.line.saturating_sub(1) as u32);
                let written = section_line
                    .map(|l| query_params::written_in_section(lines, l as usize))
                    .unwrap_or_default();
                diagnostics.extend(query_params::diagnostics(
                    op,
                    &written,
                    &url,
                    section_line.unwrap_or(request_line),
                ));
            }

            // [Form] and [Multipart] fields against a schema for that media type.
            let sections: Vec<hurl_core::ast::SectionValue> =
                request.sections.iter().map(|s| s.value.clone()).collect();
            if let Some((media, fields)) = payloads::form_fields(&sections) {
                let section_line = request
                    .sections
                    .iter()
                    .find(|s| {
                        matches!(
                            s.value,
                            hurl_core::ast::SectionValue::FormParams(..)
                                | hurl_core::ast::SectionValue::MultipartFormData(..)
                        )
                    })
                    .map(|s| s.source_info.start.line.saturating_sub(1) as u32)
                    .unwrap_or(0);
                if let Some(schema) =
                    self.find_schema(&schemas.request_schemas, &url, Some(media), Some(&method))
                {
                    diagnostics.extend(payloads::form_field_diagnostics(
                        &schema.schema_json,
                        &fields,
                        section_line,
                        &payloads::schema_name(&schema.path),
                    ));
                }
            }

            // Validate request body
            if let Some(ref body) = request.body {
                let body_line = body.space0.source_info.start.line;

                match &body.value {
                    // JSON body validation
                    // Inline JSON and ```json blocks.
                    value if payloads::json_body_text(value).is_some() => {
                        let json_str = payloads::json_body_text(value).unwrap_or_default();

                        // Skip if contains template variables (can't validate)
                        if json_str.contains("{{") {
                            continue;
                        }

                        // First: validate JSON syntax
                        let json_result: std::result::Result<serde_json::Value, _> =
                            serde_json::from_str(&json_str);

                        match json_result {
                            Ok(json_val) => {
                                // JSON is valid, now check schema if available
                                // Hurl sends JSON bodies as application/json when no header says otherwise.
                                if let Some(schema) = self.find_schema(
                                    &schemas.request_schemas,
                                    &url,
                                    content_type.as_deref().or(Some("application/json")),
                                    Some(&method),
                                ) {
                                    let errors: Vec<_> =
                                        schema.validator.iter_errors(&json_val).collect();

                                    for (i, error) in errors.iter().enumerate() {
                                        if i >= 5 {
                                            break;
                                        }

                                        diagnostics.push(Diagnostic {
                                            range: Range {
                                                start: Position {
                                                    line: body_line.saturating_sub(1) as u32,
                                                    character: 0,
                                                },
                                                end: Position {
                                                    line: body_line.saturating_sub(1) as u32,
                                                    character: 100,
                                                },
                                            },
                                            severity: Some(DiagnosticSeverity::ERROR),
                                            source: Some("hurl-schema".to_string()),
                                            code: Some(NumberOrString::String("S001".to_string())),
                                            message: format!(
                                                "Schema validation: {} (path: {})",
                                                error, error.instance_path
                                            ),
                                            ..Default::default()
                                        });
                                    }
                                }
                            }
                            Err(e) => {
                                // JSON syntax error
                                diagnostics.push(Diagnostic {
                                    range: Range {
                                        start: Position {
                                            line: body_line.saturating_sub(1) as u32,
                                            character: 0,
                                        },
                                        end: Position {
                                            line: body_line.saturating_sub(1) as u32,
                                            character: 100,
                                        },
                                    },
                                    severity: Some(DiagnosticSeverity::ERROR),
                                    source: Some("hurl-json".to_string()),
                                    code: Some(NumberOrString::String("J001".to_string())),
                                    message: format!("Invalid JSON syntax: {}", e),
                                    ..Default::default()
                                });
                            }
                        }
                    }

                    // XML body validation
                    hurl_core::ast::Bytes::Xml(xml_str) => {
                        // Hurl sends an XML body as written: `{{name}}` there is not
                        // filled in. Say so, and skip the syntax check (it can't parse).
                        if xml_str.contains("{{") {
                            diagnostics.extend(xml_template_hints(
                                xml_str,
                                body_line.saturating_sub(1),
                                lines,
                            ));
                            continue;
                        }

                        // Validate XML well-formedness
                        if let Err(e) = validate_xml_syntax(xml_str) {
                            diagnostics.push(Diagnostic {
                                range: Range {
                                    start: Position {
                                        line: body_line.saturating_sub(1) as u32,
                                        character: 0,
                                    },
                                    end: Position {
                                        line: body_line.saturating_sub(1) as u32,
                                        character: 100,
                                    },
                                },
                                severity: Some(DiagnosticSeverity::ERROR),
                                source: Some("hurl-xml".to_string()),
                                code: Some(NumberOrString::String("X001".to_string())),
                                message: format!("Invalid XML: {}", e),
                                ..Default::default()
                            });
                        }
                        // TODO: XSD schema validation (requires external library or libxml2 bindings)
                    }

                    // Other body types (multiline string, base64, file, hex) - no validation
                    _ => {}
                }
            }
        }

        diagnostics
    }

    /// Get diagnostics for .env files
    fn get_env_diagnostics(&self, _content: &str) -> Vec<Diagnostic> {
        // No diagnostics for .env files currently
        Vec::new()
    }

    pub(crate) async fn publish_diagnostics(&self, uri: &Url, content: &str) {
        let diagnostics = self.get_diagnostics(uri, content).await;
        self.client
            .publish_diagnostics(uri.clone(), diagnostics, None)
            .await;
    }

    pub(crate) async fn get_diagnostics(&self, uri: &Url, content: &str) -> Vec<Diagnostic> {
        let path = uri.path();

        // Handle .env files
        if path.ends_with(".env") || path.contains(".env.") {
            return self.get_env_diagnostics(content);
        }

        if settings_file::is_settings(path) {
            return uri
                .to_file_path()
                .map(|file| settings_file::diagnostics(&file, content))
                .unwrap_or_default();
        }

        // Only run Hurl diagnostics on .hurl files
        if !path.ends_with(".hurl") {
            return Vec::new();
        }

        let mut diagnostics = Vec::new();
        let lines: Vec<&str> = content.lines().collect();

        // Get variables for this workspace
        let workspace_vars = self.get_variables(uri).await;

        // Variables that the file's hook scripts set.
        let mut hook_variables = std::collections::HashSet::new();

        // Load assertion results from cache
        if let Some(workspace_root) = self.get_workspace_root(uri) {
            hook_variables = script_hooks::set_variables(
                content,
                &workspace_root.join(script_hooks::SCRIPTS_DIR),
            );
            // A helper file called with `hurl.run(file, { vars })` gets its inputs from the caller.
            if let Ok(path) = uri.to_file_path() {
                hook_variables.extend(script_hooks::caller_variables(&path, &workspace_root));
            }
            if self
                .cache_diagnostics
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                diagnostics.extend(self.get_assertion_diagnostics(uri, &workspace_root));
            }
            diagnostics.extend(script_hooks::diagnostics(
                content,
                &workspace_root.join(script_hooks::SCRIPTS_DIR),
            ));
        }

        // Use hurl_core parser for syntax errors
        match parser::parse_hurl_file(content) {
            Ok(hurl_file) => {
                // File parsed successfully - run linting
                // An unsaved file has no folder to look in: it is linted like a project's.
                let in_project = uri.to_file_path().map_or(true, |p| {
                    p.ancestors().skip(1).any(|d| d.join(".hurl").is_dir())
                });
                diagnostics.extend(self.lint_hurl_file(
                    &hurl_file,
                    &lines,
                    &workspace_vars,
                    &hook_variables,
                    in_project,
                    || match (uri.to_file_path(), self.get_workspace_root(uri)) {
                        (Ok(path), Some(root)) => script_hooks::set_in_other_files(&path, &root),
                        _ => Default::default(),
                    },
                ));

                // Older keywords Hurl still accepts: shown struck through, with the new name.
                for (line, start, end, old, new, what) in spec::deprecated_keywords(&hurl_file) {
                    let text = lines.get(line - 1).copied().unwrap_or("");
                    let at = |c: usize| {
                        let byte = text
                            .char_indices()
                            .nth(c - 1)
                            .map_or(text.len(), |(i, _)| i);
                        utf16_col(text, byte)
                    };
                    diagnostics.push(Diagnostic {
                        range: Range {
                            start: Position {
                                line: line as u32 - 1,
                                character: at(start),
                            },
                            end: Position {
                                line: line as u32 - 1,
                                character: at(end),
                            },
                        },
                        severity: Some(DiagnosticSeverity::HINT),
                        tags: Some(vec![DiagnosticTag::DEPRECATED]),
                        source: Some("hurl-lsp".to_string()),
                        message: format!("`{old}` is an older name of the `{new}` {what}."),
                        data: Some(serde_json::json!({ "replace": new })),
                        ..Default::default()
                    });
                }

                // Validate JSON bodies against schemas
                if let Some(workspace_root) = self.get_workspace_root(uri) {
                    diagnostics.extend(self.validate_bodies(&hurl_file, &workspace_root, &lines));
                }
                // `file,` references Hurl could not read.
                if let Some(file_root) = self.file_root_for(uri) {
                    diagnostics.extend(payloads::file_diagnostics(&hurl_file, &file_root));
                }
            }
            Err(e) => {
                let pos = e.pos;
                let line_idx = pos.line.saturating_sub(1);
                let col_idx = pos.column.saturating_sub(1);

                // Get the actual line content for context
                let line_content = lines.get(line_idx).copied().unwrap_or("");
                let line_preview = if line_content.len() > 60 {
                    format!("{}...", Self::truncate_str(line_content, 60))
                } else {
                    line_content.to_string()
                };

                // Calculate error span. Hurl counts columns in chars: slice by bytes and
                // answer in UTF-16 units.
                let byte_idx = line_content
                    .char_indices()
                    .nth(col_idx)
                    .map_or(line_content.len(), |(i, _)| i);
                let error_len = self.get_error_span_length(&e.kind, line_content, byte_idx);

                let range = Range {
                    start: Position {
                        line: line_idx as u32,
                        character: utf16_col(line_content, byte_idx),
                    },
                    end: Position {
                        line: line_idx as u32,
                        character: utf16_col(line_content, byte_idx + error_len),
                    },
                };

                // Generate detailed error message
                let (message, suggestion) = self.format_parse_error(&e.kind, line_content, col_idx);

                let full_message = if suggestion.is_empty() {
                    format!(
                        "{}\n\nLine {}: `{}`\n       {}^",
                        message,
                        pos.line,
                        line_preview,
                        " ".repeat(col_idx.min(line_preview.len()))
                    )
                } else {
                    format!(
                        "{}\n\nLine {}: `{}`\n       {}^\n\nSuggestion: {}",
                        message,
                        pos.line,
                        line_preview,
                        " ".repeat(col_idx.min(line_preview.len())),
                        suggestion
                    )
                };

                diagnostics.push(Diagnostic {
                    range,
                    severity: Some(DiagnosticSeverity::ERROR),
                    source: Some("hurl-lsp".to_string()),
                    code: Some(NumberOrString::String(self.get_error_code(&e.kind))),
                    message: full_message,
                    ..Default::default()
                });
            }
        }

        // Run additional lint checks that don't require a parsed AST
        diagnostics.extend(self.lint_raw_content(&lines));

        diagnostics
    }

    /// Get the length of the error span for highlighting
    fn get_error_span_length(
        &self,
        kind: &parser::ParseErrorKind,
        line: &str,
        col: usize,
    ) -> usize {
        use parser::ParseErrorKind::*;
        match kind {
            Method { name } => name.len().max(1),
            Expecting { value } => value.len().max(1),
            InvalidOption(opt) => opt.len().max(1),
            InvalidDurationUnit(unit) => unit.len().max(1),
            RequestSectionName { name } | ResponseSectionName { name } => name.len() + 2, // Include []
            Variable(var) => var.len() + 4, // Include {{ }}
            UrlIllegalCharacter(_) => 1,
            _ => {
                // Try to find word boundary
                let remaining = line.get(col.min(line.len())..).unwrap_or("");
                remaining
                    .find(|c: char| c.is_whitespace() || c == ']' || c == '}')
                    .unwrap_or(remaining.len())
                    .max(1)
            }
        }
    }

    /// Get error code for the diagnostic
    fn get_error_code(&self, kind: &parser::ParseErrorKind) -> String {
        use parser::ParseErrorKind::*;
        match kind {
            DuplicateSection => "E001",
            EscapeChar => "E002",
            Expecting { .. } => "E003",
            FileContentType => "E004",
            Filename => "E005",
            GraphQlVariables => "E006",
            HexDigit => "E007",
            InvalidCookieAttribute => "E008",
            InvalidDurationUnit(_) => "E009",
            InvalidOption(_) => "E010",
            Json(_) => "E011",
            JsonPathExpr => "E012",
            Method { .. } => "E013",
            Multiline => "E014",
            MultilineLanguageHint(_) => "E015",
            OddNumberOfHexDigits => "E016",
            Predicate => "E017",
            PredicateValue => "E018",
            RegexExpr { .. } => "E019",
            RequestSection => "E020",
            RequestSectionName { .. } => "E021",
            ResponseSection => "E022",
            ResponseSectionName { .. } => "E023",
            Space => "E024",
            Status => "E025",
            TemplateVariable => "E026",
            Unicode => "E027",
            UrlIllegalCharacter(_) => "E028",
            UrlInvalidStart => "E029",
            Variable(_) => "E030",
            Version => "E031",
            XPathExpr => "E032",
            Xml => "E033",
        }
        .to_string()
    }

    /// Format a parse error into a human-readable message with suggestion
    fn format_parse_error(
        &self,
        kind: &parser::ParseErrorKind,
        _line: &str,
        _col: usize,
    ) -> (String, String) {
        use parser::ParseErrorKind::*;

        match kind {
            DuplicateSection => (
                "Duplicate section found. Each section type can only appear once per request/response.".to_string(),
                "Remove the duplicate section or merge its contents with the existing one.".to_string()
            ),

            EscapeChar => (
                "Invalid escape character. Valid escape sequences are: \\n, \\r, \\t, \\\\, \\\", \\u{XXXX}".to_string(),
                "Use a valid escape sequence or remove the backslash.".to_string()
            ),

            Expecting { value } => {
                let suggestion = match value.as_str() {
                    ":" => "Add a colon after the header name, e.g., `Content-Type: application/json`",
                    "}" => "Close the template variable with `}}`",
                    "{" => "Open the template variable with `{{`",
                    "]" => "Close the section with `]`",
                    "[" => "Open a section with `[`, e.g., `[Query]`, `[Asserts]`",
                    "\"" => "Close the string with a double quote",
                    _ => ""
                };
                (
                    format!("Expected `{}` at this position.", value),
                    suggestion.to_string()
                )
            },

            FileContentType => (
                "Invalid file content type. Expected a valid MIME type.".to_string(),
                "Use a valid content type like `text/plain`, `application/octet-stream`, etc.".to_string()
            ),

            Filename => (
                "Invalid filename. The filename cannot be empty or contain invalid characters.".to_string(),
                "Provide a valid filename for the file reference.".to_string()
            ),

            GraphQlVariables => (
                "Invalid GraphQL variables. Variables must be valid JSON object.".to_string(),
                "Ensure the variables section contains valid JSON, e.g., `variables { \"id\": 1 }`".to_string()
            ),

            HexDigit => (
                "Invalid hexadecimal digit. Expected 0-9, a-f, or A-F.".to_string(),
                "Use valid hex characters: 0123456789abcdefABCDEF".to_string()
            ),

            InvalidCookieAttribute => {
                let valid_attrs = "[Value], [Expires], [Max-Age], [Domain], [Path], [Secure], [HttpOnly], [SameSite]";
                (
                    format!("Invalid cookie attribute. Valid attributes are: {}", valid_attrs),
                    "Use one of the valid cookie attributes.".to_string()
                )
            },

            InvalidDurationUnit(unit) => (
                format!("Invalid duration unit `{}`. Valid units are: ms (milliseconds), s (seconds), m (minutes).", unit),
                "Use a valid duration unit, e.g., `delay: 500ms`, `max-time: 30s`".to_string()
            ),

            InvalidOption(opt) => {
                let valid_options = "aws-sigv4, cacert, cert, compressed, connect-timeout, delay, \
                    http1.0, http1.1, http2, http3, insecure, ipv4, ipv6, location, \
                    max-redirs, max-time, output, proxy, repeat, retry, retry-interval, \
                    skip, unix-socket, user, variable, verbose, very-verbose";
                (
                    format!("Unknown option `{}`. This is not a valid Hurl option.", opt),
                    format!("Valid options include: {}", valid_options)
                )
            },

            Json(variant) => {
                let (msg, sug) = match variant {
                    parser::JsonErrorVariant::MaxDepthExceeded { max_depth } => {
                        return (
                            format!("JSON body is nested deeper than the maximum of {max_depth} levels."),
                            "Flatten the structure or move it to a file body.".to_string(),
                        );
                    }
                    parser::JsonErrorVariant::TrailingComma => (
                        "Trailing comma in JSON is not allowed.",
                        "Remove the trailing comma before the closing brace/bracket."
                    ),
                    parser::JsonErrorVariant::ExpectingElement => (
                        "Expected a JSON value (string, number, boolean, null, array, or object).",
                        "Add a valid JSON value."
                    ),
                    parser::JsonErrorVariant::EmptyElement => (
                        "Empty element in JSON array or object.",
                        "Add a value or remove the extra comma."
                    ),
                };
                (msg.to_string(), sug.to_string())
            },

            JsonPathExpr => (
                "Invalid JSONPath expression. JSONPath must start with `$` and use valid syntax.".to_string(),
                "Example: `jsonpath \"$.store.book[0].title\"` or `jsonpath \"$.users[*].name\"`".to_string()
            ),

            Method { name } => {
                let valid_methods = METHODS.join(", ");
                (
                    format!("Unknown HTTP method `{}`. ", name),
                    format!("Valid methods are: {}", valid_methods)
                )
            },

            Multiline => (
                "Invalid multiline string. Multiline strings must be enclosed in triple backticks.".to_string(),
                "Use ``` to start and end multiline strings. Optional type hint: ```json, ```xml, ```graphql".to_string()
            ),

            MultilineLanguageHint(attr) => (
                format!("Invalid multiline language hint `{}`. Valid hints are: json, xml, graphql, raw.", attr),
                "Use a valid multiline type or remove the attribute.".to_string()
            ),

            OddNumberOfHexDigits => (
                "Hex byte array must have an even number of digits (each byte is 2 hex digits).".to_string(),
                "Add or remove a hex digit to make the count even.".to_string()
            ),

            Predicate => {
                let predicates = "==, !=, >, >=, <, <=, contains, startsWith, endsWith, matches, \
                    exists, isBoolean, isCollection, isDate, isEmpty, isFloat, isInteger, \
                    isIsoDate, isList, isNumber, isObject, isString, isUuid, isIpv4, isIpv6, includes";
                (
                    "Invalid predicate. Could not parse the assertion predicate.".to_string(),
                    format!("Valid predicates: {}. Use `not` prefix for negation.", predicates)
                )
            },

            PredicateValue => (
                "Invalid predicate value. The value after the predicate is not valid.".to_string(),
                "Ensure the value matches the expected type (string, number, boolean, etc.)".to_string()
            ),

            RegexExpr { message } => (
                format!("Invalid regular expression: {}", message),
                "Check your regex syntax. Hurl uses Rust regex syntax.".to_string()
            ),

            RequestSection => (
                "Invalid request section. Expected a valid section or request body.".to_string(),
                "Valid request sections: [Query], [Form], [Multipart], [Cookies], [BasicAuth], [Options]".to_string()
            ),

            RequestSectionName { name } => (
                format!("Unknown request section `[{}]`.", name),
                "Valid request sections: [Query], [QueryStringParams], [Form], [FormParams], \
                    [Multipart], [MultipartFormData], [Cookies], [BasicAuth], [Options]".to_string()
            ),

            ResponseSection => (
                "Invalid response section. Expected [Captures] or [Asserts].".to_string(),
                "Valid response sections: [Captures], [Asserts]".to_string()
            ),

            ResponseSectionName { name } => (
                format!("Unknown response section `[{}]`.", name),
                "Valid response sections: [Captures], [Asserts]".to_string()
            ),

            Space => (
                "Expected whitespace (space or tab) at this position.".to_string(),
                "Add a space between elements.".to_string()
            ),

            Status => (
                "Invalid HTTP status code. Expected a number between 100-599 or `*` for any status.".to_string(),
                "Use a valid status code like 200, 404, 500, or `*` to match any status.".to_string()
            ),

            TemplateVariable => (
                "Invalid template variable syntax.".to_string(),
                "Use `{{variable_name}}` or `{{variable_name | filter}}`. Built-in: `{{newUuid}}`, `{{newDate}}`".to_string()
            ),

            Unicode => (
                "Invalid Unicode escape sequence. Expected \\u{XXXX} format with 1-6 hex digits.".to_string(),
                "Use format: \\u{1F600} for emoji or \\u{00E9} for 'é'".to_string()
            ),

            UrlIllegalCharacter(c) => (
                format!("Illegal character `{}` in URL. This character must be percent-encoded.", c),
                format!("Replace `{}` with `%{:02X}` or use a template variable.", c, *c as u8)
            ),

            UrlInvalidStart => (
                "Invalid URL. URLs must start with a scheme (http://, https://) or a template variable.".to_string(),
                "Example: `https://example.com` or `{{baseurl}}/api/users`".to_string()
            ),

            Variable(var) => (
                format!("Invalid variable name `{}`. Variable names must be alphanumeric with underscores.", var),
                "Use valid characters: a-z, A-Z, 0-9, _ (cannot start with a number)".to_string()
            ),

            Version => (
                "Invalid HTTP version. Expected HTTP, HTTP/1.0, HTTP/1.1, HTTP/2, or HTTP/3.".to_string(),
                "Use a valid HTTP version followed by a status code, e.g., `HTTP/1.1 200`".to_string()
            ),

            XPathExpr => (
                "Invalid XPath expression.".to_string(),
                "Example: `xpath \"//div[@class='content']\"` or `xpath \"string(/html/head/title)\"`".to_string()
            ),

            Xml => (
                "Invalid XML content.".to_string(),
                "Ensure the XML is well-formed with proper opening/closing tags.".to_string()
            ),
        }
    }

    /// Lint a successfully parsed Hurl file
    pub(crate) fn lint_hurl_file(
        &self,
        hurl_file: &hurl_core::ast::HurlFile,
        lines: &[&str],
        workspace_vars: &HashMap<String, VariableInfo>,
        hook_variables: &std::collections::HashSet<String>,
        in_project: bool,
        set_in_other_files: impl FnOnce() -> std::collections::HashSet<String>,
    ) -> Vec<Diagnostic> {
        // Read only when a variable has no value here.
        let elsewhere = once_cell::unsync::Lazy::new(set_in_other_files);
        let mut diagnostics = Vec::new();
        let mut defined_variables: std::collections::HashSet<String> =
            std::collections::HashSet::new();
        let mut used_variables: std::collections::HashSet<String> =
            std::collections::HashSet::new();

        // 1. Variables Hurl reads from the environment: HURL_VARIABLE_<name> and
        //    HURL_SECRET_<name>. (Other HURL_* names are options, like HURL_INSECURE.)
        for (key, _) in std::env::vars() {
            if let Some(var_name) = key
                .strip_prefix("HURL_VARIABLE_")
                .or_else(|| key.strip_prefix("HURL_SECRET_"))
            {
                defined_variables.insert(var_name.to_string());
            }
        }

        // 2. Collect variables from .env files (higher priority - overwrites system)
        for var_name in workspace_vars.keys() {
            defined_variables.insert(var_name.clone());
        }

        // 3. Variables set by the file's script hooks (`vars.set("name", ...)`).
        defined_variables.extend(hook_variables.iter().cloned());

        for (entry_idx, entry) in hurl_file.entries.iter().enumerate() {
            let request = &entry.request;

            // Get entry line number from request source info
            let entry_line = request.source_info.start.line.saturating_sub(1) as u32;

            // Check for missing URL
            if request.url.to_string().trim().is_empty() {
                diagnostics.push(Diagnostic {
                    range: Range {
                        start: Position {
                            line: entry_line,
                            character: 0,
                        },
                        end: Position {
                            line: entry_line,
                            character: 10,
                        },
                    },
                    severity: Some(DiagnosticSeverity::ERROR),
                    source: Some("hurl-lsp".to_string()),
                    code: Some(NumberOrString::String("L001".to_string())),
                    message: "Request is missing a URL.".to_string(),
                    ..Default::default()
                });
            }

            // `[Options] variable: name=value` defines `name` for this and later requests.
            for option in request.options() {
                if let hurl_core::ast::OptionKind::Variable(def) = &option.kind {
                    defined_variables.insert(def.name.clone());
                }
            }

            // Collect captured variables
            if let Some(response) = &entry.response {
                for capture in response.captures() {
                    defined_variables.insert(capture.name.to_string());
                }

                // Hint when nothing checks the response: no asserts, any status (`HTTP *`)
                // and no `# @after` script (whose `test()` calls are checks). `HTTP 200`
                // is itself an assertion, so it gets no hint.
                let any_status = matches!(response.status.value, hurl_core::ast::StatusValue::Any);
                let after_hook = hook_comment_above(lines, entry_line as usize, "after");
                if response.asserts().is_empty()
                    && any_status
                    && !after_hook
                    && entry_idx < hurl_file.entries.len() - 1
                {
                    let response_line = response.source_info.start.line.saturating_sub(1) as u32;
                    diagnostics.push(Diagnostic {
                        range: Range {
                            start: Position { line: response_line, character: 0 },
                            end: Position { line: response_line, character: 10 },
                        },
                        severity: Some(DiagnosticSeverity::HINT),
                        source: Some("hurl-lsp".to_string()),
                        code: Some(NumberOrString::String("L002".to_string())),
                        message: "Response has no assertions. Consider adding [Asserts] to validate the response.".to_string(),
                        ..Default::default()
                    });
                }
            } else if entry_idx < hurl_file.entries.len() - 1 {
                // No response section at all (except for last entry)
                diagnostics.push(Diagnostic {
                    range: Range {
                        start: Position { line: entry_line, character: 0 },
                        end: Position { line: entry_line, character: 10 },
                    },
                    severity: Some(DiagnosticSeverity::HINT),
                    source: Some("hurl-lsp".to_string()),
                    code: Some(NumberOrString::String("L003".to_string())),
                    message: format!("Entry {} has no response section. The response status will not be validated.", entry_idx + 1),
                    ..Default::default()
                });
            }
        }

        // Check for undefined variables (scan raw content for {{var}}), each name once: a
        // file that uses `{{host}}` in fifty requests has one thing to fix. Files without a
        // Hurl project get their values on the command line, which can't be seen from here,
        // so there it is only a note.
        let mut noted = std::collections::HashSet::new();
        for (line_num, line) in lines.iter().enumerate() {
            for cap in VAR_REGEX.captures_iter(line) {
                let var_name = &cap[1];
                used_variables.insert(var_name.to_string());

                // Skip built-in functions
                if var_name == "newUuid" || var_name == "newDate" || var_name == "getEnv" {
                    continue;
                }

                if !defined_variables.contains(var_name)
                    && !elsewhere.contains(var_name)
                    && noted.insert(var_name.to_string())
                {
                    let col = cap.get(0).map(|m| m.start()).unwrap_or(0);
                    diagnostics.push(Diagnostic {
                        range: Range {
                            start: Position {
                                line: line_num as u32,
                                character: col as u32,
                            },
                            end: Position {
                                line: line_num as u32,
                                character: (col + var_name.len() + 4) as u32,
                            },
                        },
                        severity: Some(if in_project {
                            DiagnosticSeverity::WARNING
                        } else {
                            DiagnosticSeverity::INFORMATION
                        }),
                        source: Some("hurl-lsp".to_string()),
                        code: Some(NumberOrString::String("L004".to_string())),
                        message: if in_project {
                            format!(
                                "Variable `{}` is used but not defined.\n\n\
                            Define it in:\n\
                            - .env file: `{}=value`\n\
                            - Command line: `--variable {}=value`\n\
                            - [Captures] section: `{}: jsonpath \"$.field\"`",
                                var_name, var_name, var_name, var_name
                            )
                        } else {
                            format!(
                            "Variable `{var_name}` is used but not defined in this file.\n\n\
                            If you pass it with `--variable` or a variables file, create a Hurl \
                            project here (`hurl-tools init`): it finds the values your scripts use."
                        )
                        },
                        ..Default::default()
                    });
                }
            }
        }

        diagnostics.extend(inline_query_diagnostics(lines, workspace_vars));
        diagnostics
    }

    /// Lint raw content for issues that don't require parsing
    fn lint_raw_content(&self, lines: &[&str]) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();

        for (line_num, line) in lines.iter().enumerate() {
            let trimmed = line.trim();

            // Check for tabs in indentation (style warning)
            if line.starts_with('\t') {
                diagnostics.push(Diagnostic {
                    range: Range {
                        start: Position {
                            line: line_num as u32,
                            character: 0,
                        },
                        end: Position {
                            line: line_num as u32,
                            character: 1,
                        },
                    },
                    severity: Some(DiagnosticSeverity::HINT),
                    source: Some("hurl-lsp".to_string()),
                    code: Some(NumberOrString::String("S001".to_string())),
                    message: "Consider using spaces instead of tabs for consistent formatting."
                        .to_string(),
                    ..Default::default()
                });
            }

            // Check for trailing whitespace
            if line.len() > trimmed.len() && line.ends_with(' ') {
                let trailing_start = line.trim_end().len();
                diagnostics.push(Diagnostic {
                    range: Range {
                        start: Position {
                            line: line_num as u32,
                            character: trailing_start as u32,
                        },
                        end: Position {
                            line: line_num as u32,
                            character: line.len() as u32,
                        },
                    },
                    severity: Some(DiagnosticSeverity::HINT),
                    source: Some("hurl-lsp".to_string()),
                    code: Some(NumberOrString::String("S002".to_string())),
                    message: "Trailing whitespace.".to_string(),
                    ..Default::default()
                });
            }

            // Check for common typos in sections
            let section_typos: &[(&str, &str)] = &[
                ("[Asserts]", "[Assert]"),
                ("[Asserts]", "[asserts]"),
                ("[Captures]", "[Capture]"),
                ("[Captures]", "[captures]"),
                ("[Options]", "[options]"),
                ("[Query]", "[query]"),
                ("[BasicAuth]", "[Basic Auth]"),
                ("[BasicAuth]", "[Auth]"),
            ];

            for (correct, typo) in section_typos {
                if trimmed == *typo {
                    diagnostics.push(Diagnostic {
                        range: Range {
                            start: Position {
                                line: line_num as u32,
                                character: 0,
                            },
                            end: Position {
                                line: line_num as u32,
                                character: line.len() as u32,
                            },
                        },
                        severity: Some(DiagnosticSeverity::ERROR),
                        source: Some("hurl-lsp".to_string()),
                        code: Some(NumberOrString::String("L005".to_string())),
                        message: format!(
                            "Did you mean `{}`? Section names are case-sensitive.",
                            correct
                        ),
                        ..Default::default()
                    });
                }
            }

            // Check for deprecated header syntax (no space after colon)
            if trimmed.contains(':') && !trimmed.starts_with('#') && !trimmed.starts_with('[') {
                if let Some(colon_pos) = trimmed.find(':') {
                    let after_colon = &trimmed[colon_pos + 1..];
                    if !after_colon.is_empty()
                        && !after_colon.starts_with(' ')
                        && !after_colon.starts_with('\t')
                    {
                        // Check if this looks like a header (not a URL or other content)
                        let before_colon = &trimmed[..colon_pos];
                        // A header name is one token: `GET http://host:8080` and
                        // `"key":1` are not headers.
                        let is_header_name = !before_colon.is_empty()
                            && before_colon
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
                        if is_header_name && !after_colon.starts_with("//") {
                            let line_offset = line.find(trimmed).unwrap_or(0);
                            diagnostics.push(Diagnostic {
                                range: Range {
                                    start: Position {
                                        line: line_num as u32,
                                        character: (line_offset + colon_pos + 1) as u32,
                                    },
                                    end: Position {
                                        line: line_num as u32,
                                        character: (line_offset + colon_pos + 2) as u32,
                                    },
                                },
                                severity: Some(DiagnosticSeverity::HINT),
                                source: Some("hurl-lsp".to_string()),
                                code: Some(NumberOrString::String("S003".to_string())),
                                message: "Consider adding a space after the colon for readability."
                                    .to_string(),
                                ..Default::default()
                            });
                        }
                    }
                }
            }
        }

        diagnostics
    }
}

#[cfg(test)]
mod tests;
