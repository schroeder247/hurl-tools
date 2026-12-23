//! Completion and hover in `.hurl/settings.json`, from its published schema, for editors
//! without a JSON language server of their own (VS Code has one and never sends the file
//! here). Problems come from `hurl-tools check` (see [`set_checker`]).
//!
//! The text is JSONC and usually half-typed, so the place of the cursor is read with a small
//! scanner that never fails, not with a parser.

use once_cell::sync::{Lazy, OnceCell};
use serde_json::Value;
use std::path::Path;
pub use tower_lsp::lsp_types;
use tower_lsp::lsp_types::*;

static SCHEMA: Lazy<Value> = Lazy::new(|| {
    serde_json::from_str(include_str!(
        "../../editors/vscode/schemas/hurl.settings.schema.json"
    ))
    .expect("bundled schema parses")
});

/// Checks a settings text of a project folder.
pub type Checker = fn(&Path, &str) -> Vec<Diagnostic>;
static CHECKER: OnceCell<Checker> = OnceCell::new();

/// `hurl-tools` lends its project check to the server it starts. The standalone `hurl-lsp`
/// has none, and reports nothing for settings.
pub fn set_checker(check: Checker) {
    let _ = CHECKER.set(check);
}

pub fn is_settings(path: &str) -> bool {
    path.ends_with("/.hurl/settings.json")
}

pub fn diagnostics(file: &Path, text: &str) -> Vec<Diagnostic> {
    match (CHECKER.get(), file.parent().and_then(Path::parent)) {
        (Some(check), Some(project)) => check(project, text),
        _ => Vec::new(),
    }
}

/// "Change to" for each misspelled name, which the check sends as the diagnostic's `data`.
pub fn fixes(uri: &Url, diagnostics: &[Diagnostic]) -> CodeActionResponse {
    diagnostics
        .iter()
        .filter_map(|d| {
            let name = d.data.as_ref()?.as_str()?;
            let edit = TextEdit::new(d.range, Value::from(name).to_string());
            Some(CodeActionOrCommand::CodeAction(CodeAction {
                title: format!("Change to \"{name}\""),
                kind: Some(CodeActionKind::QUICKFIX),
                diagnostics: Some(vec![d.clone()]),
                edit: Some(WorkspaceEdit::new([(uri.clone(), vec![edit])].into())),
                is_preferred: Some(true),
                ..Default::default()
            }))
        })
        .collect()
}

/// Where the cursor is.
#[derive(Debug, Default, PartialEq)]
struct Place {
    /// The keys (and list positions) that lead to the object, list or value.
    path: Vec<String>,
    /// On a key of the object at `path`, or where one can go; else on the value at `path`.
    key: bool,
    /// Byte range of the word or string under the cursor (empty where nothing is typed).
    from: usize,
    to: usize,
    /// The text of that word, when it is a finished string.
    word: Option<String>,
    /// Whether a `:` follows a key already.
    colon: bool,
}

struct Frame {
    list: bool,
    /// The member being read: its key, or its position.
    member: String,
    index: usize,
    /// In an object: whether the next word is a key.
    wants_key: bool,
    /// The member has its whole value: a comma or the end comes next.
    done: bool,
}

/// The words and brackets of JSONC, in order.
fn place(text: &str, offset: usize) -> Option<Place> {
    let b = text.as_bytes();
    let mut stack: Vec<Frame> = Vec::new();
    let path =
        |stack: &[Frame]| -> Vec<String> { stack.iter().map(|f| f.member.clone()).collect() };
    let mut i = 0;
    while i < b.len() {
        let rest = &b[i..];
        // Nothing typed at the cursor: what could go here.
        let start = i;
        let end = if rest.starts_with(b"//") {
            i + rest.iter().position(|c| *c == b'\n').unwrap_or(rest.len())
        } else if rest.starts_with(b"/*") {
            text[i + 2..].find("*/").map_or(b.len(), |n| i + n + 4)
        } else if b[i] == b'"' {
            let mut j = i + 1;
            // A string ends at its quote, or at the end of the line while it is being typed.
            while j < b.len() && b[j] != b'"' && b[j] != b'\n' {
                j += if b[j] == b'\\' { 2 } else { 1 };
            }
            (j + usize::from(b.get(j) == Some(&b'"'))).min(b.len())
        } else if b"{}[],:".contains(&b[i]) || b[i].is_ascii_whitespace() {
            i + 1
        } else {
            let mut j = i;
            while j < b.len() && !b"{}[],:\"/".contains(&b[j]) && !b[j].is_ascii_whitespace() {
                j += 1;
            }
            j.max(i + 1)
        };
        let comment = rest.starts_with(b"//") || rest.starts_with(b"/*");
        let is_word = !comment && !b"{}[],:".contains(&b[i]) && !b[i].is_ascii_whitespace();
        if offset < start || (offset == start && !is_word) {
            break;
        }
        // A string after a finished value: a key whose comma is still missing.
        if b[i] == b'"' && !comment {
            if let Some(f) = stack.last_mut().filter(|f| f.done && !f.list) {
                f.wants_key = true;
                f.done = false;
            }
        }
        // Inside this comment or word (a word also counts with the cursor right behind it).
        if comment && offset > start && offset < end {
            return None;
        }
        if is_word && offset <= end {
            let top = stack.last()?;
            let word = text.get(start..end)?;
            let whole = serde_json::from_str::<String>(word).ok();
            let after = text.get(end..)?.trim_start();
            let mut p = path(&stack);
            if !top.list && top.wants_key {
                p.pop();
            }
            return Some(Place {
                key: !top.list && top.wants_key,
                path: p,
                from: start,
                to: end,
                word: whole.or_else(|| (b[start] != b'"').then(|| word.to_string())),
                colon: after.starts_with(':'),
            });
        }
        match b[i] {
            _ if comment => {}
            b'{' | b'[' => stack.push(Frame {
                list: b[i] == b'[',
                member: if b[i] == b'[' {
                    "0".into()
                } else {
                    String::new()
                },
                index: 0,
                wants_key: b[i] == b'{',
                done: false,
            }),
            b'}' | b']' => {
                stack.pop();
                if let Some(f) = stack.last_mut() {
                    f.done = true;
                }
            }
            b',' => {
                if let Some(f) = stack.last_mut() {
                    f.done = false;
                    f.index += 1;
                    f.wants_key = !f.list;
                    if f.list {
                        f.member = f.index.to_string();
                    }
                }
            }
            b':' => {
                if let Some(f) = stack.last_mut() {
                    f.wants_key = false;
                }
            }
            b'"' => {
                if let Some(f) = stack.last_mut() {
                    if f.wants_key {
                        f.member = serde_json::from_str(&text[start..end]).unwrap_or_default();
                    } else {
                        f.done = true;
                    }
                }
            }
            _ if is_word => {
                if let Some(f) = stack.last_mut().filter(|f| !f.wants_key) {
                    f.done = true;
                }
            }
            _ => {}
        }
        i = end;
    }
    let top = stack.last().filter(|f| !f.done)?;
    let mut p = path(&stack);
    let key = top.wants_key;
    if key {
        p.pop();
    }
    Some(Place {
        key,
        path: p,
        from: offset,
        to: offset,
        ..Default::default()
    })
}

/// The schema at `path`, following references, `oneOf` and maps.
fn schema_at(path: &[String]) -> Vec<&'static Value> {
    let mut nodes = alternatives(&SCHEMA);
    for p in path {
        let mut next = Vec::new();
        for n in nodes {
            let child = n
                .get("properties")
                .and_then(|x| x.get(p))
                .or_else(|| n.get("additionalProperties").filter(|x| x.is_object()))
                .or_else(|| n.get("items"));
            if let Some(c) = child {
                next.extend(alternatives(c));
            }
        }
        nodes = next;
    }
    nodes
}

fn alternatives(node: &'static Value) -> Vec<&'static Value> {
    let mut out = vec![node];
    if let Some(target) = node
        .get("$ref")
        .and_then(Value::as_str)
        .and_then(|r| SCHEMA.pointer(r.trim_start_matches('#')))
    {
        out.extend(alternatives(target));
    }
    for n in node
        .get("oneOf")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        out.extend(alternatives(n));
    }
    out
}

fn describe(node: &Value) -> String {
    let mut out = node["description"].as_str().unwrap_or("").to_string();
    if let Some(d) = node.get("default") {
        out += &format!("\n\nDefault: `{d}`");
    }
    if let Some(values) = node["enum"].as_array() {
        let all: Vec<String> = values.iter().map(|v| format!("`{v}`")).collect();
        out += &format!("\n\nOne of {}", all.join(", "));
    }
    if let Some(e) = node["examples"].get(0) {
        out += &format!("\n\nExample: `{e}`");
    }
    out.trim().to_string()
}

fn markdown(value: String) -> MarkupContent {
    MarkupContent {
        kind: MarkupKind::Markdown,
        value,
    }
}

/// The value a new key starts with, as a snippet.
fn starter(nodes: &[&Value]) -> String {
    let has = |t: &str| nodes.iter().any(|n| n["type"] == t);
    let default = nodes.iter().find_map(|n| n.get("default"));
    if nodes.iter().any(|n| n["enum"].is_array()) {
        // The values are suggested between the quotes.
        return "\"$1\"".into();
    }
    if has("boolean") && !has("string") {
        // What someone adds the key for is the other value.
        return if default == Some(&Value::Bool(true)) {
            "${1:false}"
        } else {
            "${1:true}"
        }
        .into();
    }
    if has("string") {
        return "\"$1\"".into();
    }
    if has("array") {
        return "[$1]".into();
    }
    if has("object") {
        return "{\n\t$1\n}".into();
    }
    match default {
        Some(d) => format!("${{1:{d}}}"),
        None => "$1".into(),
    }
}

/// The keys the object at `path` has in `text`.
fn present(text: &str, path: &[String]) -> Vec<String> {
    let Some(mut v) = hurl_project::jsonc::parse(text).ok() else {
        return Vec::new();
    };
    for p in path {
        let next = match &v {
            Value::Array(a) => p.parse::<usize>().ok().and_then(|i| a.get(i)),
            v => v.get(p),
        };
        match next.cloned() {
            Some(n) => v = n,
            None => return Vec::new(),
        }
    }
    v.as_object()
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default()
}

fn offset_of(text: &str, position: Position) -> usize {
    let mut at = 0;
    for (n, line) in text.split_inclusive('\n').enumerate() {
        if n == position.line as usize {
            let mut units = 0;
            for (i, c) in line.char_indices() {
                if units >= position.character as usize || c == '\n' || c == '\r' {
                    return at + i;
                }
                units += c.len_utf16();
            }
            return at + line.len();
        }
        at += line.len();
    }
    text.len()
}

fn position_of(text: &str, offset: usize) -> Position {
    let before = &text[..offset];
    let line = before.matches('\n').count() as u32;
    let last = before.rsplit('\n').next().unwrap_or("");
    Position::new(line, last.encode_utf16().count() as u32)
}

pub fn completions(text: &str, position: Position) -> Vec<CompletionItem> {
    let offset = offset_of(text, position);
    let Some(at) = place(text, offset) else {
        return Vec::new();
    };
    let nodes = schema_at(&at.path);
    let range = Range::new(position_of(text, at.from), position_of(text, at.to));
    let item = |label: &str, new_text: String, kind, snippet: bool, doc: String, detail: &str| {
        CompletionItem {
            label: label.to_string(),
            kind: Some(kind),
            detail: (!detail.is_empty()).then(|| detail.to_string()),
            documentation: (!doc.is_empty()).then(|| Documentation::MarkupContent(markdown(doc))),
            // Matched against what is typed, quote included.
            filter_text: Some(if text[at.from..].starts_with('"') {
                format!("\"{label}\"")
            } else {
                label.to_string()
            }),
            insert_text_format: Some(if snippet {
                InsertTextFormat::SNIPPET
            } else {
                InsertTextFormat::PLAIN_TEXT
            }),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit { range, new_text })),
            ..Default::default()
        }
    };
    let mut out = Vec::new();
    if at.key {
        // A key typed so far leaves the text unparsable: read it without that word.
        let without = format!("{}{}", &text[..at.from], &text[at.to..]);
        let have = present(if at.colon { text } else { &without }, &at.path);
        for n in &nodes {
            for (name, spec) in n["properties"].as_object().into_iter().flatten() {
                let here = at.word.as_deref() == Some(name.as_str());
                if (have.contains(name) && !here)
                    || out.iter().any(|i: &CompletionItem| &i.label == name)
                {
                    continue;
                }
                let mut path = at.path.clone();
                path.push(name.clone());
                let inner = schema_at(&path);
                let new_text = if at.colon {
                    format!("\"{name}\"")
                } else {
                    format!("\"{}\": {}", name.replace('$', "\\$"), starter(&inner))
                };
                let detail = inner.iter().find_map(|n| n["type"].as_str()).unwrap_or("");
                let doc = inner
                    .iter()
                    .map(|n| describe(n))
                    .find(|d| !d.is_empty())
                    .unwrap_or_default();
                let mut i = item(
                    name,
                    new_text,
                    CompletionItemKind::PROPERTY,
                    !at.colon,
                    doc,
                    detail,
                );
                if spec["enum"].is_array() && !at.colon {
                    // Show its values right away.
                    i.command = Some(Command::new(
                        "Suggest".into(),
                        "editor.action.triggerSuggest".into(),
                        None,
                    ));
                }
                out.push(i);
            }
        }
        return out;
    }
    for n in &nodes {
        let notes = n["enumDescriptions"].as_array();
        let fixed = n.get("const").into_iter();
        for (i, v) in n["enum"]
            .as_array()
            .into_iter()
            .flatten()
            .chain(fixed)
            .enumerate()
        {
            let label = v.as_str().map_or_else(|| v.to_string(), str::to_string);
            let note = notes
                .and_then(|d| d.get(i))
                .and_then(Value::as_str)
                .unwrap_or("");
            out.push(item(
                &label,
                v.to_string(),
                CompletionItemKind::ENUM_MEMBER,
                false,
                String::new(),
                note,
            ));
        }
        if n["type"] == "boolean" {
            for (v, value) in [("true", true), ("false", false)] {
                let note = if n["default"] == value { "default" } else { "" };
                out.push(item(
                    v,
                    v.into(),
                    CompletionItemKind::VALUE,
                    false,
                    String::new(),
                    note,
                ));
            }
        }
    }
    out
}

pub fn hover(text: &str, position: Position) -> Option<Hover> {
    let at = place(text, offset_of(text, position))?;
    if at.from == at.to {
        return None;
    }
    let mut path = at.path;
    if at.key {
        path.push(at.word?);
    }
    let doc = schema_at(&path)
        .iter()
        .map(|n| describe(n))
        .find(|d| !d.is_empty())?;
    Some(Hover {
        contents: HoverContents::Markup(markdown(format!("**{}**\n\n{doc}", path.join(".")))),
        range: Some(Range::new(
            position_of(text, at.from),
            position_of(text, at.to),
        )),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The text without its `|`, and where that was.
    fn cursor(marked: &str) -> (String, Position) {
        let at = marked.find('|').unwrap();
        let text = marked.replacen('|', "", 1);
        let p = position_of(&text, at);
        (text, p)
    }
    fn labels(marked: &str) -> Vec<String> {
        let (t, p) = cursor(marked);
        completions(&t, p).into_iter().map(|i| i.label).collect()
    }
    /// The text after taking `label`.
    fn take(marked: &str, label: &str) -> String {
        let (t, p) = cursor(marked);
        let i = completions(&t, p)
            .into_iter()
            .find(|i| i.label == label)
            .unwrap_or_else(|| panic!("no {label} at {marked}"));
        let Some(CompletionTextEdit::Edit(e)) = i.text_edit else {
            panic!()
        };
        let (a, b) = (offset_of(&t, e.range.start), offset_of(&t, e.range.end));
        format!("{}{}{}", &t[..a], e.new_text, &t[b..])
    }

    #[test]
    fn keys_complete_where_they_go_and_only_once() {
        let l = labels("{\n  // options\n  \"http\": { \"maxTime\": 5, | },\n}");
        assert!(
            l.contains(&"location".into()) && !l.contains(&"maxTime".into()),
            "{l:?}"
        );
        assert!(labels("{ | }").contains(&"profiles".into()));
        assert!(labels("{ \"profiles\": { \"dev\": { \"| } } }").contains(&"retry".into()));
        assert!(labels("{ \"auth\": { \"| } }").contains(&"clientId".into()));
        assert!(
            labels("{ \"sync\": { \"sources\": [ { \"name\": \"a\" }, { | } ] } }")
                .contains(&"from".into())
        );
        // A name of the user's own: nothing to offer.
        assert!(labels("{ \"profiles\": { | } }").is_empty());
        assert!(labels("{ // com|ment\n }").is_empty());
        assert!(labels("|").is_empty());
    }

    #[test]
    fn a_key_after_a_missing_comma_belongs_to_the_object_it_is_in() {
        let run = labels("{\n  \"http\": { \"location\": true }\n  \"run\": { \"|\n}");
        assert!(run.contains(&"retry".into()), "{run:?}");
        assert!(!run.contains(&"location".into()), "{run:?}");
        let top = labels("{ \"http\": {} \"| }");
        assert!(top.contains(&"run".into()), "{top:?}");
        // Right after a value comes a comma, not another value.
        assert!(labels("{ \"http\": { \"location\": true | } }").is_empty());
    }

    #[test]
    fn taking_a_key_leaves_valid_text() {
        assert_eq!(
            take("{\"http\": {\"loc|\"}}", "location"),
            "{\"http\": {\"location\": ${1:true}}}"
        );
        assert_eq!(
            take("{\"http\": {loc|}}", "location"),
            "{\"http\": {\"location\": ${1:true}}}"
        );
        assert_eq!(
            take("{\"http\": {\"loc|\": true}}", "location"),
            "{\"http\": {\"location\": true}}"
        );
        assert_eq!(
            take("{\"cookies\": {|}}", "persist"),
            "{\"cookies\": {\"persist\": ${1:false}}}"
        );
        assert_eq!(
            take("{\"run\": {|}}", "retry"),
            "{\"run\": {\"retry\": ${1:0}}}"
        );
        assert_eq!(
            take("{\"p\": \"é\", |}", "http"),
            "{\"p\": \"é\", \"http\": {\n\t$1\n}}"
        );
        assert_eq!(take("{|}", "$schema"), "{\"\\$schema\": \"$1\"}");
    }

    #[test]
    fn values_complete_from_the_schema() {
        assert_eq!(labels("{\"http\": {\"location\": |}}"), ["true", "false"]);
        assert_eq!(
            take("{\"mcp\": {\"mutating\": \"|\"}}", "deny"),
            "{\"mcp\": {\"mutating\": \"deny\"}}"
        );
        assert_eq!(
            take("{\"mcp\": {\"mutating\": |}}", "deny"),
            "{\"mcp\": {\"mutating\": \"deny\"}}"
        );
        assert!(labels("{\"auth\": {\"method\": \"|\"}}").contains(&"oauth2".into()));
        assert!(labels("{\"auth\": \"|\"}").contains(&"none".into()));
    }

    #[test]
    fn hover_tells_what_a_key_does() {
        let (t, p) = cursor("{\n  \"run\": { \"ret|ryInterval\": 5 }\n}");
        let HoverContents::Markup(m) = hover(&t, p).unwrap().contents else {
            panic!()
        };
        assert!(m.value.starts_with("**run.retryInterval**"), "{}", m.value);
        assert!(m.value.contains("Default: `1000`"), "{}", m.value);
        let (t, p) = cursor("{ \"nothing|\": 1 }");
        assert!(hover(&t, p).is_none());
    }

    #[test]
    fn no_place_in_any_half_typed_text_panics() {
        let text = "\u{feff}{ // é\n \"http\": { \"headers\": [\"X: é\\\"\", ], /* 😀 */ \"a\\";
        for end in (0..=text.len()).filter(|i| text.is_char_boundary(*i)) {
            for line in 0..4 {
                for c in 0..40 {
                    completions(&text[..end], Position::new(line, c));
                    hover(&text[..end], Position::new(line, c));
                }
            }
        }
    }
}
