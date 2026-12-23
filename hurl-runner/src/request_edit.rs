//! A request as written in a `.hurl` file, for hooks to read, and the changes a `before`
//! hook makes to it, applied to a copy of the file.
//!
//! The copy keeps every other line as it was, so the entry index is the same and only the
//! lines after the changed request move: [`EditedFile::original_line`] maps them back.

use std::collections::BTreeMap;

use base64::Engine;
use hurl_core::ast::{
    Bytes, JsonValue, MultilineString, MultilineStringKind, OptionKind, SectionValue, Template,
    TemplateElement,
};
use hurl_script::{Header, ParamEdit, RequestEdits};
use serde_json::Value;

/// Where the parts of one request are in its file (1-based, inclusive lines).
#[derive(Debug, Clone, Default)]
pub struct RequestLayout {
    pub method_line: usize,
    /// Each header: its line and name.
    pub headers: Vec<(usize, String)>,
    /// `[Query]` sections: the section's line and each parameter's line and name.
    pub query_sections: Vec<(usize, Vec<(usize, String)>)>,
    /// Each cookie of `[Cookies]`: its line and name.
    pub cookies: Vec<(usize, String)>,
    /// The line of `[Form]` or `[Multipart]`, which make the body.
    pub form_line: Option<usize>,
    /// The line of `[BasicAuth]`.
    pub basic_auth_line: Option<usize>,
    /// Lines of `[Options]` that add a header, with the header's name.
    pub option_headers: Vec<(usize, String)>,
    /// Lines of the body, if any.
    pub body: Option<(usize, usize)>,
    /// The last line that belongs to the request (body included).
    pub end_line: usize,
}

/// What a hook reads about a request before it is sent.
#[derive(Debug, Clone, Default)]
pub struct WrittenRequest {
    pub method: String,
    pub url_template: String,
    pub url: String,
    pub headers: Vec<Header>,
    pub query: Vec<Header>,
    pub cookies: Vec<Header>,
    pub body: Option<String>,
    pub layout: RequestLayout,
}

/// Fills in `{{name}}` placeholders whose variable is known; leaves the rest as written.
fn render(t: &Template, vars: &BTreeMap<String, Value>) -> String {
    let mut out = String::new();
    for e in &t.elements {
        match e {
            TemplateElement::String { value, .. } => out.push_str(value),
            TemplateElement::Placeholder(p) => {
                let name = p.expr.to_string();
                match vars.get(name.trim()) {
                    Some(Value::String(s)) => out.push_str(s),
                    Some(v) => out.push_str(&v.to_string()),
                    None => out.push_str(&format!("{{{{{name}}}}}")),
                }
            }
        }
    }
    out
}

/// Fills in `{{name}}` in raw text (JSON and multiline bodies).
fn render_text(text: &str, vars: &BTreeMap<String, Value>) -> String {
    static RE: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| {
        regex::Regex::new(r"\{\{\s*([A-Za-z_][A-Za-z0-9_-]*)\s*\}\}").unwrap()
    });
    RE.replace_all(text, |c: &regex::Captures| match vars.get(&c[1]) {
        Some(Value::String(s)) => s.clone(),
        Some(v) => v.to_string(),
        None => c[0].to_string(),
    })
    .into_owned()
}

/// A JSON body as Hurl sends it: values are escaped inside strings, and white space is kept
/// or left out (Hurl does so for GraphQL variables). Unknown `{{name}}` stay as written.
fn render_json(json: &JsonValue, vars: &BTreeMap<String, Value>, spaces: bool) -> String {
    let space = |s: &str| if spaces { s.to_string() } else { String::new() };
    match json {
        JsonValue::Null => "null".to_string(),
        JsonValue::Number(n) => n.clone(),
        JsonValue::Boolean(b) => b.to_string(),
        JsonValue::Placeholder(p) => {
            let name = p.expr.to_string();
            match vars.get(name.trim()) {
                Some(Value::String(s)) => s.clone(),
                Some(v) => v.to_string(),
                None => format!("{{{{{name}}}}}"),
            }
        }
        JsonValue::String(t) => {
            let mut out = String::from('"');
            for e in &t.elements {
                match e {
                    TemplateElement::String { source, .. } => out.push_str(source.as_str()),
                    TemplateElement::Placeholder(p) => {
                        let name = p.expr.to_string();
                        match vars.get(name.trim()) {
                            Some(Value::String(s)) => push_json_escaped(&mut out, s),
                            Some(v) => push_json_escaped(&mut out, &v.to_string()),
                            None => out.push_str(&format!("{{{{{name}}}}}")),
                        }
                    }
                }
            }
            out.push('"');
            out
        }
        JsonValue::List { space0, elements } => {
            let items: Vec<String> = elements
                .iter()
                .map(|e| {
                    let value = render_json(&e.value, vars, spaces);
                    format!("{}{value}{}", space(&e.space0), space(&e.space1))
                })
                .collect();
            format!("[{}{}]", space(space0), items.join(","))
        }
        JsonValue::Object { space0, elements } => {
            let items: Vec<String> = elements
                .iter()
                .map(|e| {
                    format!(
                        "{}\"{}\"{}:{}{}{}",
                        space(&e.space0),
                        render(&e.name, vars),
                        space(&e.space1),
                        space(&e.space2),
                        render_json(&e.value, vars, spaces),
                        space(&e.space3)
                    )
                })
                .collect();
            format!("{{{}{}}}", space(space0), items.join(","))
        }
    }
}

/// The characters Hurl escapes in a value put inside a JSON string.
fn push_json_escaped(out: &mut String, text: &str) {
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
}

/// Lines `from..=to` of `lines` (1-based), joined.
fn slice(lines: &[&str], from: usize, to: usize) -> String {
    lines
        .get(from.saturating_sub(1)..to.min(lines.len()))
        .map(|l| l.join("\n"))
        .unwrap_or_default()
}

/// Steps back from `line` over blank and comment lines.
fn trim_back(lines: &[&str], mut line: usize, floor: usize) -> usize {
    while line > floor {
        let t = lines.get(line - 1).map(|l| l.trim()).unwrap_or("");
        if t.is_empty() || t.starts_with('#') {
            line -= 1;
        } else {
            break;
        }
    }
    line
}

/// Reads request `index` (1-based) of `content`. `None` if the file doesn't parse.
pub fn written_request(
    content: &str,
    index: u32,
    vars: &BTreeMap<String, Value>,
) -> Option<WrittenRequest> {
    let file = hurl_core::parser::parse_hurl_file(content).ok()?;
    let entries = &file.entries;
    let entry = entries.get(index as usize - 1)?;
    let lines: Vec<&str> = content.lines().collect();
    let req = &entry.request;
    let method_line = req.url.source_info.start.line;

    // The request ends before its response, or before the next request.
    let limit = match &entry.response {
        Some(r) => r.version.source_info.start.line - 1,
        None => entries
            .get(index as usize)
            .map(|n| n.request.url.source_info.start.line - 1)
            .unwrap_or(lines.len()),
    };

    let mut layout = RequestLayout {
        method_line,
        ..Default::default()
    };
    let mut headers = Vec::new();
    for h in &req.headers {
        let name = render(&h.key, vars);
        layout
            .headers
            .push((h.key.source_info.start.line, name.clone()));
        headers.push(Header {
            name,
            value: render(&h.value, vars),
        });
    }

    let url_template = req.url.to_string();
    let url = render(&req.url, vars);
    let mut query: Vec<Header> = url
        .split_once('?')
        .map(|(_, q)| {
            q.split('&')
                .filter(|p| !p.is_empty())
                .map(|p| {
                    let (n, v) = p.split_once('=').unwrap_or((p, ""));
                    Header {
                        name: n.to_string(),
                        value: v.to_string(),
                    }
                })
                .collect()
        })
        .unwrap_or_default();
    let mut cookies = Vec::new();
    for s in &req.sections {
        match &s.value {
            SectionValue::QueryParams(params, _) => {
                let mut items = Vec::new();
                for p in params {
                    let name = render(&p.key, vars);
                    items.push((p.key.source_info.start.line, name.clone()));
                    query.push(Header {
                        name,
                        value: render(&p.value, vars),
                    });
                }
                layout
                    .query_sections
                    .push((s.source_info.start.line, items));
            }
            SectionValue::Cookies(list) => {
                for c in list {
                    layout
                        .cookies
                        .push((c.name.source_info.start.line, render(&c.name, vars)));
                    cookies.push(Header {
                        name: render(&c.name, vars),
                        value: render(&c.value, vars),
                    });
                }
            }
            SectionValue::FormParams(..) | SectionValue::MultipartFormData(..) => {
                layout.form_line = Some(s.source_info.start.line);
            }
            SectionValue::BasicAuth(_) => {
                layout.basic_auth_line = Some(s.source_info.start.line);
            }
            SectionValue::Options(options) => {
                for o in options {
                    let header = match &o.kind {
                        OptionKind::User(_) | OptionKind::AwsSigV4(_) => "Authorization".into(),
                        OptionKind::Compressed(_) => "Accept-Encoding".into(),
                        OptionKind::Header(h) => {
                            let h = render(h, vars);
                            h.split(':').next().unwrap_or_default().trim().to_string()
                        }
                        _ => continue,
                    };
                    let line = o.space0.source_info.start.line;
                    layout.option_headers.push((line, header));
                }
            }
            _ => {}
        }
    }

    let mut body = None;
    let mut end_line = trim_back(&lines, limit, method_line);
    if let Some(b) = &req.body {
        let start = b.space0.source_info.end.line;
        let end = trim_back(&lines, limit, start);
        layout.body = Some((start, end));
        end_line = end;
        let raw = slice(&lines, start, end);
        body = match &b.value {
            Bytes::Json(json) => Some(render_json(json, vars, true)),
            Bytes::Xml(_) => Some(render_text(raw.trim(), vars)),
            Bytes::OnelineString(t) => Some(render(t, vars)),
            // Sent as JSON, which is what a script that signs or checks it needs to see.
            Bytes::MultilineString(MultilineString {
                kind: MultilineStringKind::GraphQl(graphql),
                ..
            }) => {
                let query = Value::from(render(&graphql.value, vars).trim());
                Some(match &graphql.variables {
                    Some(v) => {
                        let variables = render_json(&v.value, vars, false);
                        format!(r#"{{"query":{query},"variables":{variables}}}"#)
                    }
                    None => format!(r#"{{"query":{query}}}"#),
                })
            }
            Bytes::MultilineString(_) => {
                let inner = raw.trim();
                let inner = inner.strip_prefix("```").unwrap_or(inner);
                let inner = inner.strip_suffix("```").unwrap_or(inner);
                // The first line holds the optional language (```json).
                let inner = inner.split_once('\n').map(|(_, rest)| rest).unwrap_or("");
                Some(render_text(inner, vars))
            }
            Bytes::Base64(_) | Bytes::Hex(_) | Bytes::File(_) => None,
        };
    }
    layout.end_line = end_line.max(method_line);

    Some(WrittenRequest {
        method: req.method.to_string(),
        url_template,
        url,
        headers,
        query,
        cookies,
        body,
        layout,
    })
}

/// A `.hurl` file with one request changed.
#[derive(Debug, Clone)]
pub struct EditedFile {
    pub content: String,
    /// Last line of the changed request in the original file and in the copy.
    pub old_end: usize,
    pub new_end: usize,
    pub method_line: usize,
    /// Set when every line after the changed request has the same number in the copy as
    /// in the original file, so Hurl can report the copy under the original file's name:
    /// how many lines the changed request itself moved up.
    pub moved_up: Option<usize>,
}

impl EditedFile {
    /// The line in the original file of `line` in the copy.
    pub fn original_line(&self, line: usize) -> usize {
        if let Some(moved_up) = self.moved_up {
            return if line > self.old_end || line + moved_up < self.method_line {
                line
            } else {
                // Inside the changed request, which may have moved up.
                self.method_line
            };
        }
        if line > self.new_end {
            line + self.old_end - self.new_end
        } else if line > self.old_end.min(self.new_end) {
            self.method_line
        } else {
            line
        }
    }
}

/// Escapes a header or query value for a Hurl key-value line.
fn escape_value(v: &str) -> String {
    v.replace('\\', "\\\\").replace('#', "\\#")
}

fn escape_key(v: &str) -> String {
    escape_value(v).replace(':', "\\:")
}

/// Applies a `before` hook's changes to request `index` of `content`.
pub fn apply(content: &str, written: &WrittenRequest, edits: &RequestEdits) -> EditedFile {
    let layout = &written.layout;
    let lines: Vec<&str> = content.lines().collect();
    let names_of = |list: &[ParamEdit], f: &dyn Fn(&ParamEdit) -> bool| -> Vec<String> {
        list.iter()
            .filter(|e| f(e))
            .map(|e| e.name.to_ascii_lowercase())
            .collect()
    };
    // Every header/parameter replaced or deleted goes; then `set`/`add` ones are added
    // back in order. A `delete` after a `set` of the same name removes it again.
    let mut header_list: Vec<(String, String)> = Vec::new();
    for e in &edits.headers {
        let lower = e.name.to_ascii_lowercase();
        if e.op != "add" {
            header_list.retain(|(n, _)| n.to_ascii_lowercase() != lower);
        }
        if e.op != "delete" {
            header_list.push((e.name.clone(), e.value.clone().unwrap_or_default()));
        }
    }
    let dropped_headers = names_of(&edits.headers, &|e| e.op != "add");
    let mut query_list: Vec<(String, String)> = Vec::new();
    for e in &edits.query {
        if e.op != "add" {
            query_list.retain(|(n, _)| n != &e.name);
        }
        if e.op != "delete" {
            query_list.push((e.name.clone(), e.value.clone().unwrap_or_default()));
        }
    }
    let dropped_query: Vec<String> = edits
        .query
        .iter()
        .filter(|e| e.op != "add")
        .map(|e| e.name.clone())
        .collect();

    let has_content_type = written
        .headers
        .iter()
        .filter(|h| !dropped_headers.contains(&h.name.to_ascii_lowercase()))
        .chain(
            header_list
                .iter()
                .map(|(n, v)| Header {
                    name: n.clone(),
                    value: v.clone(),
                })
                .collect::<Vec<_>>()
                .iter(),
        )
        .any(|h| h.name.eq_ignore_ascii_case("content-type"));
    if let (Some(ct), false, Some(_)) = (&edits.content_type, has_content_type, &edits.body) {
        header_list.push(("Content-Type".into(), ct.clone()));
    }

    let mut out: Vec<String> = Vec::new();
    let start = layout.method_line;
    out.extend(lines[..start - 1].iter().map(|l| l.to_string()));

    // The method line, with the URL's own query parameters dropped where replaced.
    let method = edits
        .method
        .clone()
        .unwrap_or_else(|| written.method.clone());
    let mut url = edits
        .url
        .clone()
        .unwrap_or_else(|| written.url_template.clone());
    if !dropped_query.is_empty() {
        if let Some((base, q)) = url.clone().split_once('?') {
            let kept: Vec<&str> = q
                .split('&')
                .filter(|p| {
                    let n = p.split_once('=').map(|(n, _)| n).unwrap_or(p);
                    !dropped_query.iter().any(|d| d == n)
                })
                .collect();
            url = if kept.is_empty() {
                base.to_string()
            } else {
                format!("{base}?{}", kept.join("&"))
            };
        }
    }
    let original = lines[start - 1];
    let indent: String = original.chars().take_while(|c| c.is_whitespace()).collect();
    if edits.method.is_some() || edits.url.is_some() || !dropped_query.is_empty() {
        out.push(format!("{indent}{method} {url}"));
    } else {
        out.push(original.to_string());
    }

    let header_lines: Vec<usize> = layout.headers.iter().map(|(l, _)| *l).collect();
    let last_header = header_lines.iter().copied().max().unwrap_or(start);
    let query_items: Vec<(usize, String)> = layout
        .query_sections
        .iter()
        .flat_map(|(_, items)| items.iter().cloned())
        .collect();
    let first_query_section = layout
        .query_sections
        .first()
        .map(|(l, items)| items.iter().map(|(l, _)| *l).max().unwrap_or(*l));
    let body = layout.body;

    let mut line = start + 1;
    let push_headers = |out: &mut Vec<String>| {
        for (n, v) in &header_list {
            out.push(format!("{}: {}", escape_key(n), escape_value(v)));
        }
    };
    let query_lines = || -> Vec<String> {
        query_list
            .iter()
            .map(|(n, v)| format!("{}: {}", escape_key(n), escape_value(v)))
            .collect()
    };
    if last_header == start {
        push_headers(&mut out);
        if first_query_section.is_none() && !query_list.is_empty() {
            out.push("[Query]".into());
            out.extend(query_lines());
        }
    }
    while line <= layout.end_line {
        let text = lines[line - 1];
        let in_body = body.is_some_and(|(a, b)| line >= a && line <= b);
        if in_body && edits.body.is_some() {
            if Some(line) == body.map(|(a, _)| a) {
                out.push(body_line(edits.body.as_deref().unwrap_or("")));
            }
            line += 1;
            continue;
        }
        let dropped_header = header_lines.contains(&line)
            && layout
                .headers
                .iter()
                .any(|(l, n)| *l == line && dropped_headers.contains(&n.to_ascii_lowercase()));
        let dropped_param = query_items
            .iter()
            .any(|(l, n)| *l == line && dropped_query.contains(n));
        if !dropped_header && !dropped_param {
            out.push(text.to_string());
        }
        if line == last_header && last_header != start {
            push_headers(&mut out);
            if first_query_section.is_none() && !query_list.is_empty() {
                out.push("[Query]".into());
                out.extend(query_lines());
            }
        }
        if Some(line) == first_query_section {
            out.extend(query_lines());
        }
        line += 1;
    }
    if body.is_none() {
        if let Some(b) = &edits.body {
            out.push(body_line(b));
        }
    }
    let old_end = layout.end_line;
    let moved_up = keep_line_numbers(&mut out, start, old_end);
    let new_end = out.len();
    out.extend(
        lines[old_end.min(lines.len())..]
            .iter()
            .map(|l| l.to_string()),
    );
    let mut content_out = out.join("\n");
    content_out.push('\n');
    EditedFile {
        content: content_out,
        old_end,
        new_end,
        method_line: start,
        moved_up,
    }
}

/// Makes the lines after the changed request keep their numbers, so Hurl's messages about
/// the copy (an assert at line 40) are right about the real file. `out` holds the copy up
/// to the end of the changed request, which starts at line `start` and ended at `old_end`.
///
/// A request that got shorter is padded with blank lines. One that grew gives up as many
/// blank or comment lines above it (earlier requests don't run in the copy); the request
/// itself then moves up by that much, which is returned. Returns `None`, changing nothing,
/// when there aren't enough such lines.
fn keep_line_numbers(out: &mut Vec<String>, start: usize, old_end: usize) -> Option<usize> {
    let len = out.len();
    if len <= old_end {
        out.resize(old_end, String::new());
        return Some(0);
    }
    let extra = len - old_end;
    let spare: Vec<usize> = (0..start - 1)
        .rev()
        .filter(|&i| {
            let t = out[i].trim_start();
            t.is_empty() || t.starts_with('#')
        })
        .take(extra)
        .collect();
    if spare.len() < extra {
        return None;
    }
    // `spare` is in descending order, so removing one doesn't move the next.
    for i in spare {
        out.remove(i);
    }
    Some(extra)
}

/// A body Hurl sends as is, with no `{{templates}}`: base64 of the text.
fn body_line(text: &str) -> String {
    format!(
        "base64,{};",
        base64::engine::general_purpose::STANDARD.encode(text.as_bytes())
    )
}

/// Something to add to a file: see [`addition`].
#[derive(Debug, Clone, Copy)]
pub enum Addition<'a> {
    /// An assert of a request's response, as written in `[Asserts]`.
    Assert(&'a str),
    /// A capture: `name: query`.
    Capture(&'a str),
    /// A request of its own.
    Request(&'a str),
}

/// Where `what` goes in `content`, and as which lines: the lines are to be inserted after
/// line `.0` (1-based; 0 is the top). Asserts and captures go to request `index` (1-based),
/// whose response had `status`; a request goes after that one, or to the top for 0.
/// `None` if the file doesn't parse or has no such request.
pub fn addition(
    content: &str,
    index: usize,
    what: Addition,
    status: u16,
) -> Option<(usize, Vec<String>)> {
    use hurl_core::ast::SectionValue;
    let file = hurl_core::parser::parse_hurl_file(content).ok()?;
    let lines: Vec<&str> = content.lines().collect();
    let line_of = |i: usize| {
        let next = file.entries.get(i);
        next.map(|n| n.request.url.source_info.start.line)
    };
    let entry = match index.checked_sub(1) {
        Some(i) => Some(file.entries.get(i)?),
        None => None,
    };
    // The last line of the request before, without the comments that lead the next one.
    let limit = line_of(index).map_or(lines.len(), |l| l - 1);
    let end = trim_back(
        &lines,
        limit,
        index.checked_sub(1).and_then(line_of).unwrap_or(0),
    );

    let (text, captures) = match what {
        Addition::Request(text) => {
            let mut out: Vec<String> = text.trim().lines().map(str::to_string).collect();
            // At the top, after a comment that is about the whole file.
            let at = match entry {
                Some(_) => end,
                None => {
                    let mut start = limit;
                    while start > 0 && lines[start - 1].trim_start().starts_with('#') {
                        start -= 1;
                    }
                    start
                }
            };
            if at > 0 && !lines[at - 1].trim().is_empty() {
                out.insert(0, String::new());
            }
            if lines.get(at).is_some_and(|l| !l.trim().is_empty()) {
                out.push(String::new());
            }
            return Some((at, out));
        }
        Addition::Assert(text) => (text, false),
        Addition::Capture(text) => (text, true),
    };
    let mut out: Vec<String> = text.trim().lines().map(str::to_string).collect();
    let header = if captures { "[Captures]" } else { "[Asserts]" };
    let Some(response) = &entry?.response else {
        out.insert(0, header.to_string());
        out.insert(0, format!("HTTP {status}"));
        return Some((end, out));
    };
    let section = response.sections.iter().find(|s| match s.value {
        SectionValue::Captures(_) => captures,
        SectionValue::Asserts(_) => !captures,
        _ => false,
    });
    let first = response.version.source_info.start.line;
    let from = section.map_or(first, |s| s.source_info.start.line);
    // The section ends where the next one, the body or the next request starts.
    let next = response
        .sections
        .iter()
        .map(|s| s.source_info.start.line)
        .filter(|l| section.is_some() && *l > from)
        .min();
    let body = response
        .body
        .as_ref()
        .map(|b| b.space0.source_info.start.line);
    let limit = next.or(body).map_or(limit, |l| l - 1);
    if section.is_none() {
        out.insert(0, header.to_string());
    }
    Some((trim_back(&lines, limit, from), out))
}

#[cfg(test)]
mod addition_tests {
    use super::*;

    fn add(content: &str, index: usize, what: Addition) -> String {
        let (at, new) = addition(content, index, what, 201).expect("a place");
        let mut lines: Vec<String> = content.lines().map(str::to_string).collect();
        lines.splice(at..at, new);
        let text = lines.join("\n") + "\n";
        hurl_core::parser::parse_hurl_file(&text).unwrap_or_else(|_| panic!("parses:\n{text}"));
        text
    }

    #[test]
    fn asserts_and_captures_go_to_their_section() {
        let file = "GET http://x/1\nHTTP 200\n[Captures]\nid: jsonpath \"$.id\"\n\n[Asserts]\nstatus == 200\n\n# next\nGET http://x/2\n";
        let assert = Addition::Assert("jsonpath \"$.a\" exists");
        assert_eq!(
            add(file, 1, assert),
            file.replace(
                "status == 200\n",
                "status == 200\njsonpath \"$.a\" exists\n"
            )
        );
        assert_eq!(
            add(file, 1, Addition::Capture("t: body")),
            file.replace("\"$.id\"\n", "\"$.id\"\nt: body\n")
        );
        // No response part yet: it gets one, with the status it had.
        assert_eq!(
            add(file, 2, assert),
            format!("{file}HTTP 201\n[Asserts]\njsonpath \"$.a\" exists\n")
        );
    }

    #[test]
    fn a_new_section_goes_before_the_body() {
        let file = "GET http://x/1\nHTTP 200\nX-A: b\n{\"id\": 1}\n";
        assert_eq!(
            add(file, 1, Addition::Assert("duration < 9")),
            "GET http://x/1\nHTTP 200\nX-A: b\n[Asserts]\nduration < 9\n{\"id\": 1}\n"
        );
        let file = "GET http://x/1\nHTTP 200\n[Asserts]\nstatus == 200\n```\n# text\n```\n";
        let out = add(file, 1, Addition::Capture("t: body"));
        assert!(
            out.contains("status == 200\n[Captures]\nt: body\n```\n"),
            "{out}"
        );
    }

    #[test]
    fn requests_go_between_others_and_leave_their_comments() {
        let file = "# About\n\n# one\nGET http://x/1\n```\n# text\n```\n\n# two\nGET http://x/2\n";
        let new = Addition::Request("GET http://x/new\nHTTP 200");
        assert_eq!(
            add(file, 1, new),
            file.replace("```\n\n# two", "```\n\nGET http://x/new\nHTTP 200\n\n# two")
        );
        assert_eq!(
            add(file, 0, new),
            file.replace("\n# one", "\nGET http://x/new\nHTTP 200\n\n# one")
        );
        assert!(add(file, 2, new).ends_with("/2\n\nGET http://x/new\nHTTP 200\n"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    const FILE: &str = "# first\nGET {{host}}/a?x=1&y=2\nAccept: text/plain\nX-Old: 1\n[Query]\nz: 3\n\nHTTP 200\n[Asserts]\nstatus == 200\n\nPOST {{host}}/b\n{\"id\": {{id}}}\n\nHTTP 201\n";

    fn vars() -> BTreeMap<String, Value> {
        BTreeMap::from([("host".into(), json!("http://h")), ("id".into(), json!(7))])
    }

    #[test]
    fn reads_the_written_request() {
        let w = written_request(FILE, 1, &vars()).unwrap();
        assert_eq!(w.url, "http://h/a?x=1&y=2");
        assert_eq!(w.url_template, "{{host}}/a?x=1&y=2");
        assert_eq!(w.headers.len(), 2);
        let q: Vec<_> = w.query.iter().map(|h| h.name.as_str()).collect();
        assert_eq!(q, ["x", "y", "z"]);
        assert_eq!(w.layout.end_line, 6);
        let b = written_request(FILE, 2, &vars()).unwrap();
        assert_eq!(b.body.as_deref(), Some("{\"id\": 7}"));
        assert_eq!(b.layout.body, Some((13, 13)));
    }

    #[test]
    fn applies_header_query_and_body_changes() {
        let w = written_request(FILE, 1, &vars()).unwrap();
        let edits = RequestEdits {
            headers: vec![
                ParamEdit {
                    op: "set".into(),
                    name: "X-Sig".into(),
                    value: Some("a#b".into()),
                    at: None,
                },
                ParamEdit {
                    op: "delete".into(),
                    name: "x-old".into(),
                    value: None,
                    at: None,
                },
            ],
            query: vec![
                ParamEdit {
                    op: "set".into(),
                    name: "y".into(),
                    value: Some("9".into()),
                    at: None,
                },
                ParamEdit {
                    op: "delete".into(),
                    name: "z".into(),
                    value: None,
                    at: None,
                },
            ],
            body: Some("{\"a\":1}".into()),
            content_type: Some("application/json".into()),
            ..Default::default()
        };
        let e = apply(FILE, &w, &edits);
        let expected = "# first\nGET {{host}}/a?x=1\nAccept: text/plain\nX-Sig: a\\#b\nContent-Type: application/json\n[Query]\ny: 9\nbase64,eyJhIjoxfQ==;\n\nHTTP 200\n[Asserts]\nstatus == 200\n";
        assert!(e.content.starts_with(expected), "{}", e.content);
        hurl_core::parser::parse_hurl_file(&e.content).expect("still parses");
        // `status == 200` was line 10 and is now line 12.
        assert_eq!(e.original_line(12), 10);
        assert_eq!(e.original_line(2), 2);
    }

    #[test]
    fn replaces_a_body_and_adds_a_query_section() {
        let w = written_request(FILE, 2, &vars()).unwrap();
        let edits = RequestEdits {
            query: vec![ParamEdit {
                op: "add".into(),
                name: "p".into(),
                value: Some("1".into()),
                at: None,
            }],
            body: Some("hi {{x}}".into()),
            ..Default::default()
        };
        let e = apply(FILE, &w, &edits);
        assert!(
            e.content
                .ends_with("POST {{host}}/b\n[Query]\np: 1\nbase64,aGkge3t4fX0=;\n\nHTTP 201\n"),
            "{}",
            e.content
        );
        hurl_core::parser::parse_hurl_file(&e.content).expect("still parses");
        // Two blank lines above the request made room for the two new ones, so
        // `HTTP 201` is still line 15 and Hurl's messages about the copy are right.
        assert_eq!(e.moved_up, Some(2));
        assert_eq!(e.content.lines().nth(14), Some("HTTP 201"));
        assert_eq!(e.original_line(15), 15);
        assert_eq!(e.original_line(10), 12);
    }

    #[test]
    fn a_request_that_got_shorter_keeps_the_lines_after_it() {
        let w = written_request(FILE, 1, &vars()).unwrap();
        let edits = RequestEdits {
            headers: vec![ParamEdit {
                op: "delete".into(),
                name: "X-Old".into(),
                value: None,
                at: None,
            }],
            ..Default::default()
        };
        let e = apply(FILE, &w, &edits);
        hurl_core::parser::parse_hurl_file(&e.content).expect("still parses");
        assert_eq!(e.moved_up, Some(0));
        assert_eq!(e.content.lines().count(), FILE.lines().count());
        assert_eq!(e.content.lines().nth(9), Some("status == 200"));
        assert!(!e.content.contains("X-Old"));
    }

    #[test]
    fn a_request_without_room_above_it_is_reported_as_a_copy() {
        let w = written_request(FILE, 1, &vars()).unwrap();
        let edits = RequestEdits {
            headers: (0..3)
                .map(|i| ParamEdit {
                    at: None,
                    op: "add".into(),
                    name: format!("X-{i}"),
                    value: Some("1".into()),
                })
                .collect(),
            ..Default::default()
        };
        let e = apply(FILE, &w, &edits);
        assert_eq!(e.moved_up, None);
        assert_eq!(e.original_line(13), 10);
    }
}
