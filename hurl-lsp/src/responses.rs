//! The last response of a request: completion of paths in it, and its assert results.

use crate::context::{
    entry_index_at, find_current_entry_method, find_current_entry_url, request_start_above,
};
use crate::schemas::{schema_skeleton, LoadedSchema, SchemaMapping};
use crate::HurlLanguageServer;
use hurl_project::results::{AssertResult, EntryResult, FileResults, Header};
use quick_xml::events::Event;
use quick_xml::Reader;
use std::fs;
use std::path::Path;
use tower_lsp::lsp_types::*;

/// The results of `uri`'s requests that haven't changed since they ran.
fn load_valid_cache(uri: &Url, workspace_root: &Path) -> Option<FileResults> {
    let mut cache = load_cache(uri, workspace_root)?;
    let content = fs::read_to_string(uri.to_file_path().ok()?).ok()?;
    let lines: Vec<&str> = content.lines().collect();
    cache.entries.retain(|entry| entry.is_current(&lines));
    Some(cache)
}

/// The results of `uri` as written, including requests edited since they ran.
fn load_cache(uri: &Url, workspace_root: &Path) -> Option<FileResults> {
    FileResults::read(workspace_root, &uri.to_file_path().ok()?)
}

/// Format hover text for an `[Asserts]` section header.
fn format_assert_section_hover(
    entry: &EntryResult,
    file_lines: &[&str],
    timestamp: &str,
) -> Option<String> {
    let passed = entry.asserts.iter().filter(|a| a.success).count();
    let failed = entry.asserts.iter().filter(|a| !a.success).count();
    let total = entry.asserts.len();

    if total == 0 {
        return None;
    }

    let mut text = String::new();

    if failed == 0 {
        text.push_str(&format!("**Asserts: {} passed** ✓\n\n", total));
    } else {
        text.push_str(&format!(
            "**Asserts: {} passed, {} failed** ✗\n\n",
            passed, failed
        ));
    }

    let status_str = entry
        .status
        .map(|s| format!("HTTP {}", s))
        .unwrap_or_default();
    text.push_str(&format!(
        "`{}` — {} — {}ms\n\n",
        entry.request, status_str, entry.time_ms
    ));

    text.push_str("---\n\n");

    for assert in &entry.asserts {
        let icon = if assert.success { "✓" } else { "✗" };
        let line_content = if assert.line > 0 {
            file_lines
                .get((assert.line - 1) as usize)
                .map(|l| l.trim())
                .unwrap_or("?")
        } else {
            "?"
        };
        if assert.success {
            text.push_str(&format!("- {} `{}`\n", icon, line_content));
        } else {
            let err = assert.message.as_deref().unwrap_or("assertion failed");
            text.push_str(&format!("- {} `{}` — {}\n", icon, line_content, err));
        }
    }

    text.push_str(&format!("\n_Last run: {}_", timestamp));

    Some(text)
}

/// Format hover text for an individual assert line.
fn format_assert_line_hover(entry: &EntryResult, line_1based: u32) -> Option<String> {
    let matching: Vec<&AssertResult> = entry
        .asserts
        .iter()
        .filter(|a| a.line == line_1based)
        .collect();

    if matching.is_empty() {
        return None;
    }

    let status_str = entry
        .status
        .map(|s| format!("HTTP {}", s))
        .unwrap_or_default();
    let request_summary = format!("`{}` — {} — {}ms", entry.request, status_str, entry.time_ms);

    let mut text = String::new();

    for (i, assert) in matching.iter().enumerate() {
        if i > 0 {
            text.push_str("\n\n---\n\n");
        }
        if assert.success {
            text.push_str("**Assertion passed** ✓\n\n");
            text.push_str(&format!("_{}_", request_summary));
        } else {
            text.push_str("**Assertion failed** ✗\n\n");
            if let Some(msg) = &assert.message {
                text.push_str(&format!("```\n{}\n```\n\n", msg));
            }
            text.push_str(&format!("_{}_", request_summary));
        }
    }

    Some(text)
}

/// If the text before the cursor ends inside `jsonpath "$...`, returns the path typed so far.
fn jsonpath_prefix(text_before_cursor: &str) -> Option<&str> {
    let start = text_before_cursor.rfind("jsonpath \"")? + "jsonpath \"".len();
    let path = &text_before_cursor[start..];
    (path.starts_with('$') && !path.contains('"')).then_some(path)
}

/// The XPath typed so far when the cursor is inside `xpath "/...`.
fn xpath_prefix(text_before_cursor: &str) -> Option<&str> {
    let start = text_before_cursor.rfind("xpath \"")? + "xpath \"".len();
    let path = &text_before_cursor[start..];
    (path.starts_with('/') && !path.contains('"')).then_some(path)
}

/// The header name typed so far when the cursor is inside `header "...` of an assert
/// or capture.
fn header_prefix(text_before_cursor: &str) -> Option<&str> {
    let trimmed = text_before_cursor.trim_start();
    let start = trimmed.rfind("header \"")? + "header \"".len();
    let name = &trimmed[start..];
    (!name.contains('"')).then_some(name)
}

/// An element of a cached XML or HTML body: its name and children.
#[derive(Debug, Default)]
struct XmlNode {
    name: String,
    children: Vec<XmlNode>,
}

/// The element tree of `xml`, under a nameless document node. Stops at the first error.
fn xml_tree(xml: &str) -> XmlNode {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().check_end_names = false;
    let mut stack = vec![XmlNode::default()];
    let mut seen = 0;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name = e.local_name().into_inner().to_string();
                stack.push(XmlNode {
                    name,
                    children: Vec::new(),
                });
            }
            Ok(Event::Empty(e)) => {
                let name = e.local_name().into_inner().to_string();
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(XmlNode {
                        name,
                        children: Vec::new(),
                    });
                }
            }
            Ok(Event::End(_)) if stack.len() > 1 => {
                let done = stack.pop().unwrap_or_default();
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(done);
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        seen += 1;
        if seen > 100_000 {
            break;
        }
    }
    while stack.len() > 1 {
        let done = stack.pop().unwrap_or_default();
        if let Some(parent) = stack.last_mut() {
            parent.children.push(done);
        }
    }
    stack.pop().unwrap_or_default()
}

/// Element names to complete at the end of a typed XPath, from the cached body's elements.
/// Follows simple absolute paths (`/a/b[1]/c`); after `//` offers every element name.
fn xpath_completions(xml: &str, typed: &str) -> Vec<CompletionItem> {
    let tree = xml_tree(xml);
    let (path, partial) = typed.rsplit_once('/').unwrap_or(("", typed));
    let mut names: Vec<String> = Vec::new();
    if typed.contains("//") {
        fn all(node: &XmlNode, out: &mut Vec<String>) {
            for c in &node.children {
                out.push(c.name.clone());
                all(c, out);
            }
        }
        all(&tree, &mut names);
    } else {
        let mut level: Vec<&XmlNode> = vec![&tree];
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            let name = seg.split('[').next().unwrap_or(seg);
            level = level
                .iter()
                .flat_map(|n| n.children.iter())
                .filter(|c| name == "*" || c.name == name)
                .collect();
        }
        names = level
            .iter()
            .flat_map(|n| n.children.iter().map(|c| c.name.clone()))
            .collect();
    }
    names.sort();
    names.dedup();
    names
        .into_iter()
        .filter(|n| n.starts_with(partial))
        .map(|n| CompletionItem {
            label: n,
            kind: Some(CompletionItemKind::FIELD),
            documentation: Some(Documentation::String(
                "From the last response of this request".to_string(),
            )),
            ..Default::default()
        })
        .collect()
}

/// Header names of the cached response that start with `typed`.
fn header_completions(headers: &[Header], typed: &str) -> Vec<CompletionItem> {
    let mut seen = std::collections::HashSet::new();
    headers
        .iter()
        .filter(|h| h.name.to_lowercase().starts_with(&typed.to_lowercase()))
        .filter(|h| seen.insert(h.name.to_lowercase()))
        .map(|h| CompletionItem {
            label: h.name.clone(),
            kind: Some(CompletionItemKind::FIELD),
            detail: Some(h.value.clone()),
            documentation: Some(Documentation::String(
                "From the last response of this request".to_string(),
            )),
            ..Default::default()
        })
        .collect()
}

/// One step of a JSONPath as typed in an assert or capture.
#[derive(Debug, PartialEq)]
enum PathStep {
    Key(String),
    Index(usize),
    Wildcard,
}

/// Splits a typed JSONPath into its complete steps and the partial key after the last `.`.
/// Returns `None` for paths this simple walker does not follow (filters, recursive descent).
fn parse_typed_jsonpath(path: &str) -> Option<(Vec<PathStep>, String)> {
    let mut rest = path.strip_prefix('$')?;
    let mut steps = Vec::new();
    loop {
        if rest.is_empty() {
            return Some((steps, String::new()));
        }
        if let Some(after) = rest.strip_prefix('.') {
            if after.starts_with('.') {
                return None;
            }
            let end = after.find(['.', '[']).unwrap_or(after.len());
            if end == after.len() {
                return Some((steps, after.to_string()));
            }
            steps.push(PathStep::Key(after[..end].to_string()));
            rest = &after[end..];
        } else {
            let after = rest.strip_prefix('[')?;
            let close = after.find(']')?;
            let inner = after[..close].trim();
            let step = if inner == "*" {
                PathStep::Wildcard
            } else if let Ok(i) = inner.parse::<usize>() {
                PathStep::Index(i)
            } else {
                let quoted = inner
                    .strip_prefix('\'')
                    .and_then(|k| k.strip_suffix('\''))?;
                PathStep::Key(quoted.to_string())
            };
            steps.push(step);
            rest = &after[close + 1..];
        }
    }
}

/// Follows `steps` into `value`; a wildcard or index on an array takes that (or the first) element.
fn walk_json<'a>(
    value: &'a serde_json::Value,
    steps: &[PathStep],
) -> Option<&'a serde_json::Value> {
    steps.iter().try_fold(value, |v, step| match (step, v) {
        (PathStep::Key(k), serde_json::Value::Object(m)) => m.get(k),
        (PathStep::Index(i), serde_json::Value::Array(a)) => a.get(*i),
        (PathStep::Wildcard, serde_json::Value::Array(a)) => a.first(),
        _ => None,
    })
}

/// A short description of a JSON value for completion details.
fn json_preview(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Object(m) => format!("object ({} keys)", m.len()),
        serde_json::Value::Array(a) => format!("array ({} items)", a.len()),
        serde_json::Value::String(s) if s.chars().count() > 40 => {
            format!("\"{}…\"", s.chars().take(40).collect::<String>())
        }
        other => other.to_string(),
    }
}

pub(crate) fn jsonpath_completions(body: &serde_json::Value, typed: &str) -> Vec<CompletionItem> {
    let Some((steps, _partial)) = parse_typed_jsonpath(typed) else {
        return Vec::new();
    };
    match walk_json(body, &steps) {
        Some(serde_json::Value::Object(map)) => map
            .iter()
            .map(|(k, v)| {
                let simple =
                    !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                CompletionItem {
                    label: k.clone(),
                    kind: Some(CompletionItemKind::FIELD),
                    detail: Some(json_preview(v)),
                    documentation: Some(Documentation::String(
                        "From the last response of this request".to_string(),
                    )),
                    insert_text: Some(if simple {
                        k.clone()
                    } else {
                        format!("['{}']", k.replace('\'', "\\'"))
                    }),
                    ..Default::default()
                }
            })
            .collect(),
        Some(serde_json::Value::Array(items)) => vec![
            CompletionItem {
                label: "[0]".to_string(),
                kind: Some(CompletionItemKind::FIELD),
                detail: Some(format!("first of {} items", items.len())),
                ..Default::default()
            },
            CompletionItem {
                label: "[*]".to_string(),
                kind: Some(CompletionItemKind::FIELD),
                detail: Some("every item".to_string()),
                ..Default::default()
            },
        ],
        _ => Vec::new(),
    }
}

impl HurlLanguageServer {
    /// JSONPath key completion from the cached last response of the entry at `position`.
    pub(crate) fn cached_jsonpath_completions(
        &self,
        uri: &Url,
        content: &str,
        position: Position,
    ) -> Option<Vec<CompletionItem>> {
        let line = content.lines().nth(position.line as usize)?;
        let before: String = line.chars().take(position.character as usize).collect();
        enum Query<'a> {
            JsonPath(&'a str),
            XPath(&'a str),
            Header(&'a str),
        }
        let query = jsonpath_prefix(&before)
            .map(Query::JsonPath)
            .or_else(|| xpath_prefix(&before).map(Query::XPath))
            .or_else(|| header_prefix(&before).map(Query::Header))?;
        // Inside `xpath "` or `header "` nothing else fits, so say so rather than fall
        // back to keywords; a JSONPath falls back to the generic path completions.
        let fallback = match query {
            Query::JsonPath(_) => None,
            _ => Some(Vec::new()),
        };
        let items = (|| {
            let root = self.get_workspace_root(uri)?;
            // The request is usually being edited while completing, so its cached hash no
            // longer matches: find it by position in the file instead of by line and hash.
            let cache = load_cache(uri, &root)?;
            let index = entry_index_at(content, position.line)?;
            let entry = cache.entries.iter().find(|e| e.index == index)?;
            let response = entry.response.as_ref()?;
            Some(match query {
                Query::JsonPath(typed) => jsonpath_completions(response.body.as_ref()?, typed),
                Query::XPath(typed) => xpath_completions(response.body.as_ref()?.as_str()?, typed),
                Query::Header(typed) => header_completions(&response.headers, typed),
            })
        })();
        match items {
            Some(items) if !items.is_empty() => Some(items),
            _ => match query {
                // Before a run: the shape the API description gives this response.
                Query::JsonPath(typed) => self
                    .schema_jsonpath_completions(uri, content, position, typed)
                    .filter(|items| !items.is_empty())
                    .or(fallback),
                _ => fallback,
            },
        }
    }

    /// JSONPath key completion from the response schema matching the entry at `position`
    /// (by URL, method and the status in its `HTTP` line).
    fn schema_jsonpath_completions(
        &self,
        uri: &Url,
        content: &str,
        position: Position,
        typed: &str,
    ) -> Option<Vec<CompletionItem>> {
        let root = self.get_workspace_root(uri)?;
        let lines: Vec<&str> = content.lines().collect();
        let at = position.line as usize;
        let url = find_current_entry_url(&lines, at)?;
        let method = find_current_entry_method(&lines, at);
        let start = request_start_above(&lines, at)?;
        let status = lines[start..=at.min(lines.len().saturating_sub(1))]
            .iter()
            .rev()
            .find_map(|l| {
                let rest = l.trim_start().strip_prefix("HTTP")?;
                let rest =
                    rest.trim_start_matches(|c: char| c == '/' || c == '.' || c.is_ascii_digit());
                rest.split_whitespace().next().map(str::to_string)
            });
        let root_key = root.to_string_lossy().to_string();
        let schemas = self
            .schemas
            .entry(root_key)
            .or_insert_with(|| self.load_schemas(&root));
        let candidates: Vec<&(SchemaMapping, LoadedSchema)> = schemas
            .response_schemas
            .iter()
            .filter(|(_, s)| {
                match (
                    &status,
                    s.schema_json.get("x-status").and_then(|v| v.as_str()),
                ) {
                    (Some(want), Some(have)) => want == have || want == "*",
                    _ => true,
                }
            })
            .collect();
        let schema = candidates.iter().find_map(|pair| {
            self.find_schema(
                std::slice::from_ref(*pair),
                &url,
                Some("application/json"),
                method.as_deref(),
            )
        })?;
        let skeleton = schema_skeleton(&schema.schema_json, &schema.schema_json, 0);
        let mut items = jsonpath_completions(&skeleton, typed);
        for item in &mut items {
            item.documentation = Some(Documentation::String(format!(
                "From the response schema {}",
                schema
                    .path
                    .file_name()
                    .map(|f| f.to_string_lossy().to_string())
                    .unwrap_or_default()
            )));
        }
        Some(items)
    }

    /// Reads assertion results from .hurl.cache and generates diagnostics.
    pub(crate) fn get_assertion_diagnostics(
        &self,
        uri: &Url,
        workspace_root: &Path,
    ) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();

        let cache = match load_valid_cache(uri, workspace_root) {
            Some(c) => c,
            None => return diagnostics,
        };

        for entry in &cache.entries {
            for assert in &entry.asserts {
                if !assert.success {
                    let line = assert.line.saturating_sub(1); // Convert to 0-indexed
                    let message = assert.message.as_deref().unwrap_or("Assertion failed");
                    diagnostics.push(Diagnostic {
                        range: Range {
                            start: Position { line, character: 0 },
                            end: Position {
                                line,
                                character: 100,
                            },
                        },
                        severity: Some(DiagnosticSeverity::ERROR),
                        code: Some(NumberOrString::String("hurl-assert-fail".to_string())),
                        source: Some("hurl".to_string()),
                        message: format!("✗ {}", message),
                        related_information: None,
                        tags: None,
                        code_description: None,
                        data: None,
                    });
                }
            }
        }

        // A run's summary is not a problem: the client shows it in its status bar and log.

        diagnostics
    }

    /// Hover for `[Asserts]` section header: summary of all assertions for the entry.
    pub(crate) fn get_assert_section_hover(
        &self,
        uri: &Url,
        line_1based: u32,
        file_lines: &[&str],
    ) -> Option<String> {
        let workspace_root = self.get_workspace_root(uri)?;
        let cache = load_valid_cache(uri, &workspace_root)?;

        let entry = cache
            .entries
            .iter()
            .find(|e| line_1based >= e.line && line_1based < e.end_line)?;

        format_assert_section_hover(entry, file_lines, &cache.timestamp)
    }

    /// Hover for an individual assert line: pass/fail result.
    pub(crate) fn get_assert_line_hover(&self, uri: &Url, line_1based: u32) -> Option<String> {
        let workspace_root = self.get_workspace_root(uri)?;
        let cache = load_valid_cache(uri, &workspace_root)?;

        let entry = cache
            .entries
            .iter()
            .find(|e| line_1based >= e.line && line_1based < e.end_line)?;

        format_assert_line_hover(entry, line_1based)
    }
}

#[cfg(test)]
mod tests;
