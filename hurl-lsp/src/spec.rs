//! The Hurl language catalog (generated into `hurl_spec.rs` from the Hurl docs) and the
//! completion and hover built on it: queries, filters, predicates, `[Options]`, functions,
//! sections and multiline string types.
//!
//! Assert and capture lines are read token by token, so a word gets the meaning it has in
//! its position: `regex` the query or the filter, `location` the filter or the option.

use tower_lsp::lsp_types::*;

pub use crate::hurl_spec::*;

pub struct QuerySpec {
    pub name: &'static str,
    pub snippet: &'static str,
    pub summary: &'static str,
    pub doc: &'static str,
    pub example: &'static str,
    pub url: &'static str,
}

pub struct PredicateSpec {
    pub name: &'static str,
    pub snippet: &'static str,
    pub summary: &'static str,
    pub example: &'static str,
    pub takes_value: bool,
    /// Set for an older name the parser still accepts.
    pub replaced_by: Option<&'static str>,
}

pub struct FilterSpec {
    pub name: &'static str,
    pub snippet: &'static str,
    pub summary: &'static str,
    pub input: &'static str,
    pub output: &'static str,
    pub example: &'static str,
    pub url: &'static str,
    /// Set for an older name the parser still accepts.
    pub replaced_by: Option<&'static str>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum OptionKind {
    Bool,
    Duration,
    Integer,
    Count,
    String,
    File,
    Variable,
    Verbosity,
    Tls,
}

pub struct OptionSpec {
    pub name: &'static str,
    pub kind: OptionKind,
    pub summary: &'static str,
    pub doc: &'static str,
    pub example: &'static str,
    pub cli: &'static str,
    pub url: &'static str,
}

pub struct FunctionSpec {
    pub name: &'static str,
    pub summary: &'static str,
    pub url: &'static str,
}

pub struct SectionSpec {
    pub name: &'static str,
    pub alias: Option<&'static str>,
    pub request: bool,
    pub summary: &'static str,
    pub url: &'static str,
}

pub fn query(name: &str) -> Option<&'static QuerySpec> {
    QUERIES.iter().find(|q| q.name == name)
}
pub fn filter(name: &str) -> Option<&'static FilterSpec> {
    FILTERS.iter().find(|f| f.name == name)
}
pub fn predicate(name: &str) -> Option<&'static PredicateSpec> {
    PREDICATES.iter().find(|p| p.name == name)
}
pub fn option(name: &str) -> Option<&'static OptionSpec> {
    OPTIONS.iter().find(|o| o.name == name)
}
pub fn function(name: &str) -> Option<&'static FunctionSpec> {
    FUNCTIONS.iter().find(|f| f.name == name)
}
pub fn section(name: &str) -> Option<&'static SectionSpec> {
    SECTIONS
        .iter()
        .find(|s| s.name == name || s.alias == Some(name))
}

/// Number of arguments a query or filter takes: its snippet's distinct tab stops.
pub fn arity(snippet: &str) -> usize {
    let b = snippet.as_bytes();
    let mut stops = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'\\' {
            i += 2;
            continue;
        }
        if b[i] == b'$' {
            let mut j = i + 1;
            if j < b.len() && b[j] == b'{' {
                j += 1;
            }
            let start = j;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            if j > start {
                let n = &snippet[start..j];
                if n != "0" && !stops.contains(&n) {
                    stops.push(n);
                }
            }
            i = j.max(i + 1);
            continue;
        }
        i += 1;
    }
    stops.len()
}

// ---------------------------------------------------------------------------------------------
// Assert and capture lines

/// A token of an assert or capture line: byte span in the line, and its text.
#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

/// Splits a line into tokens: words, "quoted strings", /regex/, `backticks`, {{templates}},
/// and `hex,…;` / `base64,…;` / `file,…;` literals. A `#` outside a token starts a comment.
pub fn tokenize(line: &str) -> Vec<Token> {
    let b = line.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c == b' ' || c == b'\t' {
            i += 1;
            continue;
        }
        if c == b'#' {
            break;
        }
        let start = i;
        if c == b'"' || c == b'`' {
            i += 1;
            while i < b.len() && b[i] != c {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            i = (i + 1).min(b.len());
        } else if c == b'/' {
            i += 1;
            while i < b.len() && b[i] != b'/' {
                i += if b[i] == b'\\' { 2 } else { 1 };
            }
            i = (i + 1).min(b.len());
        } else if line[i..].starts_with("{{") {
            i = line[i..].find("}}").map_or(b.len(), |e| i + e + 2);
        } else if ["hex,", "base64,", "file,"]
            .iter()
            .any(|p| line[i..].starts_with(p))
        {
            i = line[i..].find(';').map_or(b.len(), |e| i + e + 1);
        } else {
            while i < b.len() && b[i] != b' ' && b[i] != b'\t' {
                i += 1;
            }
        }
        let end = i.min(b.len());
        out.push(Token {
            start,
            end,
            text: line[start..end].to_string(),
        });
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// `name:` of a capture.
    CaptureName,
    Query,
    Filter,
    /// An argument of the query or filter before it.
    Argument,
    Not,
    Predicate,
    Value,
    Redact,
    Unknown,
}

/// What each token of an assert (or capture) line is.
pub fn roles(tokens: &[Token], capture: bool) -> Vec<Role> {
    let mut roles = Vec::with_capacity(tokens.len());
    let mut i = 0;
    if capture {
        if let Some(t) = tokens.first() {
            if t.text.ends_with(':') {
                roles.push(Role::CaptureName);
                i = 1;
            }
        }
    }
    // Query and its arguments.
    if let Some(t) = tokens.get(i) {
        match query(&t.text) {
            Some(q) => {
                roles.push(Role::Query);
                for _ in 0..arity(q.snippet) {
                    if roles.len() < tokens.len() {
                        roles.push(Role::Argument);
                    }
                }
            }
            None => roles.push(Role::Unknown),
        }
    }
    let mut predicate_seen = false;
    while roles.len() < tokens.len() {
        let t = &tokens[roles.len()].text;
        if predicate_seen {
            roles.push(Role::Value);
            continue;
        }
        if capture && t == "redact" {
            roles.push(Role::Redact);
        } else if !capture && t == "not" {
            roles.push(Role::Not);
        } else if let Some(f) = filter(t) {
            roles.push(Role::Filter);
            for _ in 0..arity(f.snippet) {
                if roles.len() < tokens.len() {
                    roles.push(Role::Argument);
                }
            }
        } else if !capture && predicate(t).is_some() {
            roles.push(Role::Predicate);
            predicate_seen = true;
        } else {
            roles.push(Role::Unknown);
        }
    }
    roles
}

/// What may come at a cursor at byte `col` of an assert or capture line.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Expect {
    Query,
    /// Filters, then (in an assert) `not` and predicates, or (in a capture) `redact`.
    FilterOrEnd,
    /// Inside or right after an argument or value: nothing to offer.
    Nothing,
}

pub fn expect_at(line: &str, col: usize, capture: bool) -> Expect {
    let col = col.min(line.len());
    let before = &line[..col];
    let tokens = tokenize(before);
    // The token under the cursor (no space before the cursor) is being typed.
    let typing = !before.is_empty() && !before.ends_with([' ', '\t']);
    let done: &[Token] = if typing && !tokens.is_empty() {
        &tokens[..tokens.len() - 1]
    } else {
        &tokens
    };
    if let Some(t) = tokens.last() {
        // In an unclosed string, regex or template: not a keyword position.
        let open = |q: char| t.text.starts_with(q) && (t.text.len() == 1 || !t.text.ends_with(q));
        if typing && (open('"') || open('`') || open('/')) {
            return Expect::Nothing;
        }
    }
    let r = roles(done, capture);
    let real = r.iter().filter(|r| **r != Role::CaptureName).count();
    if real == 0 {
        return if capture && done.is_empty() {
            // Before `name:` nothing is a query yet.
            Expect::Nothing
        } else {
            Expect::Query
        };
    }
    // An argument still missing after the last query or filter?
    let mut owed = 0usize;
    for (k, role) in r.iter().enumerate() {
        match role {
            Role::Query => owed = query(&done[k].text).map_or(0, |q| arity(q.snippet)),
            Role::Filter => owed = filter(&done[k].text).map_or(0, |f| arity(f.snippet)),
            Role::Argument => owed = owed.saturating_sub(1),
            _ => {}
        }
    }
    if owed > 0 {
        return Expect::Nothing;
    }
    if r.contains(&Role::Predicate) || r.contains(&Role::Redact) {
        Expect::Nothing
    } else {
        Expect::FilterOrEnd
    }
}

fn md_doc(value: String) -> Option<Documentation> {
    Some(Documentation::MarkupContent(MarkupContent {
        kind: MarkupKind::Markdown,
        value,
    }))
}

pub fn query_markdown(q: &QuerySpec) -> String {
    let mut s = format!("**{}** query\n\n{}", q.name, q.summary);
    if !q.doc.is_empty() {
        s.push_str("\n\n");
        s.push_str(q.doc);
    }
    if !q.example.is_empty() {
        s.push_str(&format!("\n\n```hurl\n{}\n```", q.example));
    }
    s.push_str(&format!("\n\n[Hurl docs]({})", q.url));
    s
}

pub fn filter_markdown(f: &FilterSpec) -> String {
    let mut s = format!(
        "**{}** filter · {} → {}\n\n{}",
        f.name, f.input, f.output, f.summary
    );
    if !f.example.is_empty() {
        s.push_str(&format!("\n\n```hurl\n{}\n```", f.example));
    }
    s.push_str(&format!("\n\n[Hurl docs]({})", f.url));
    s
}

pub fn predicate_markdown(p: &PredicateSpec) -> String {
    let arg = if p.takes_value {
        " · takes a value"
    } else {
        ""
    };
    let mut s = format!("**{}** predicate{arg}\n\n{}", p.name, p.summary);
    if !p.example.is_empty() {
        s.push_str(&format!("\n\n```hurl\n{}\n```", p.example));
    }
    s.push_str("\n\nPrefix with `not` to negate it.\n\n[Hurl docs](https://hurl.dev/docs/asserting-response.html#predicates)");
    s
}

pub fn option_markdown(o: &OptionSpec) -> String {
    let mut s = format!(
        "**{}** option · {}\n\n{}",
        o.name,
        kind_label(o.kind),
        o.doc
    );
    s.push_str(&format!("\n\n```hurl\n[Options]\n{}\n```", o.example));
    if !o.cli.is_empty() {
        s.push_str(&format!(
            "\n\nApplies to this request only. For every request: `{}` on the command line, or the matching key in `.hurl/settings.json`.",
            o.cli
        ));
    }
    if o.name == "variable" {
        s.push_str("\n\nA variable set here stays defined for the next requests of the file.");
    }
    s.push_str(&format!("\n\n[Hurl docs]({})", o.url));
    s
}

pub fn section_markdown(sec: &SectionSpec) -> String {
    let side = if sec.request { "Request" } else { "Response" };
    let mut s = format!("**[{}]** · {side} section\n\n{}", sec.name, sec.summary);
    if let Some(alias) = sec.alias {
        s.push_str(&format!("\n\nAlso written `[{alias}]`."));
    }
    s.push_str(&format!("\n\n[Hurl docs]({})", sec.url));
    s
}

pub fn function_markdown(f: &FunctionSpec) -> String {
    format!(
        "**{}** function\n\n{}\n\n```hurl\n{{{{{}}}}}\n```\n\n[Hurl docs]({})",
        f.name, f.summary, f.name, f.url
    )
}

fn kind_label(k: OptionKind) -> &'static str {
    match k {
        OptionKind::Bool => "boolean",
        OptionKind::Duration => "duration (ms, s, m; default unit per option)",
        OptionKind::Integer => "integer",
        OptionKind::Count => "integer (-1 for unlimited)",
        OptionKind::String => "text",
        OptionKind::File => "file path",
        OptionKind::Variable => "name=value",
        OptionKind::Verbosity => "brief | verbose | debug",
        OptionKind::Tls => "1.0 | 1.1 | 1.2 | 1.3",
    }
}

fn snippet_item(
    label: &str,
    kind: CompletionItemKind,
    detail: String,
    doc: String,
    snippet: &str,
    sort: String,
) -> CompletionItem {
    CompletionItem {
        label: label.to_string(),
        kind: Some(kind),
        detail: Some(detail),
        documentation: md_doc(doc),
        insert_text: Some(snippet.to_string()),
        insert_text_format: Some(InsertTextFormat::SNIPPET),
        sort_text: Some(sort),
        ..Default::default()
    }
}

pub fn query_items() -> Vec<CompletionItem> {
    QUERIES
        .iter()
        .map(|q| {
            snippet_item(
                q.name,
                CompletionItemKind::FUNCTION,
                q.summary.to_string(),
                query_markdown(q),
                q.snippet,
                format!("0{}", q.name),
            )
        })
        .collect()
}

pub fn filter_items(sort_prefix: char) -> Vec<CompletionItem> {
    FILTERS
        .iter()
        .map(|f| {
            let mut item = snippet_item(
                f.name,
                CompletionItemKind::METHOD,
                format!("Filter · {} → {}", f.input, f.output),
                filter_markdown(f),
                f.snippet,
                format!("{sort_prefix}{}", f.name),
            );
            if f.replaced_by.is_some() {
                item.tags = Some(vec![CompletionItemTag::DEPRECATED]);
                item.sort_text = Some(format!("9{}", f.name));
            }
            item
        })
        .collect()
}

pub fn predicate_items(sort_prefix: char) -> Vec<CompletionItem> {
    // In the manual's order: `==` first.
    let mut items: Vec<CompletionItem> = PREDICATES
        .iter()
        .enumerate()
        .map(|(i, p)| {
            let mut item = snippet_item(
                p.name,
                CompletionItemKind::OPERATOR,
                p.summary.lines().next().unwrap_or_default().to_string(),
                predicate_markdown(p),
                p.snippet,
                format!("{sort_prefix}{i:02}"),
            );
            if p.replaced_by.is_some() {
                item.tags = Some(vec![CompletionItemTag::DEPRECATED]);
                item.sort_text = Some(format!("9{}", p.name));
            }
            item
        })
        .collect();
    items.push(CompletionItem {
        label: "not".to_string(),
        kind: Some(CompletionItemKind::KEYWORD),
        detail: Some("Negates the predicate that follows".to_string()),
        documentation: md_doc("`not contains \"x\"`, `not exists`, `not isEmpty`…".to_string()),
        insert_text: Some("not ".to_string()),
        sort_text: Some(format!("{sort_prefix}99not")),
        command: Some(retrigger()),
        ..Default::default()
    });
    items
}

fn retrigger() -> Command {
    Command {
        title: "Trigger completion".to_string(),
        command: "editor.action.triggerSuggest".to_string(),
        arguments: None,
    }
}

/// Completion in an `[Asserts]` (or `[Captures]`) line at byte `col`.
pub fn line_items(line: &str, col: usize, capture: bool) -> Vec<CompletionItem> {
    match expect_at(line, col, capture) {
        Expect::Query => query_items(),
        Expect::FilterOrEnd => {
            let mut items = filter_items('1');
            if capture {
                items.push(CompletionItem {
                    label: "redact".to_string(),
                    kind: Some(CompletionItemKind::KEYWORD),
                    detail: Some("Treat the captured value as a secret".to_string()),
                    documentation: md_doc(
                        "The value is redacted from logs and reports, like a `--secret`.\n\n[Hurl docs](https://hurl.dev/docs/capturing-response.html#redacting-secrets)"
                            .to_string(),
                    ),
                    sort_text: Some("0redact".to_string()),
                    ..Default::default()
                });
            } else {
                // After `not`, only predicates.
                let before = &line[..col.min(line.len())];
                let tokens = tokenize(before);
                let typing = !before.is_empty() && !before.ends_with([' ', '\t']);
                let done = tokens.len() - usize::from(typing && !tokens.is_empty());
                let negated = done > 0 && tokens[done - 1].text == "not";
                let preds = predicate_items('0');
                if negated {
                    return preds.into_iter().filter(|p| p.label != "not").collect();
                }
                items.extend(preds);
            }
            items
        }
        Expect::Nothing => Vec::new(),
    }
}

/// Completion in an `[Options]` line: option names, or values once `name:` is typed.
pub fn option_line_items(line: &str, col: usize) -> Vec<CompletionItem> {
    let before = &line[..col.min(line.len())];
    if let Some((key, _)) = before.split_once(':') {
        let key = key.trim();
        return option(key).map(option_value_items).unwrap_or_default();
    }
    OPTIONS
        .iter()
        .map(|o| {
            let value = match o.kind {
                OptionKind::Bool => "${1|true,false|}".to_string(),
                OptionKind::Verbosity => "${1|brief,verbose,debug|}".to_string(),
                OptionKind::Tls => "${1|1.2,1.3,1.1,1.0|}".to_string(),
                _ => {
                    let ex = o.example.split_once(':').map_or("", |(_, v)| v.trim());
                    format!(
                        "${{1:{}}}",
                        ex.replace('\\', "\\\\")
                            .replace('$', "\\$")
                            .replace('}', "\\}")
                    )
                }
            };
            snippet_item(
                o.name,
                CompletionItemKind::PROPERTY,
                format!("{} · {}", o.summary, kind_label(o.kind)),
                option_markdown(o),
                &format!("{}: {}", o.name, value),
                o.name.to_string(),
            )
        })
        .collect()
}

fn option_value_items(o: &OptionSpec) -> Vec<CompletionItem> {
    let values: &[(&str, &str)] = match o.kind {
        OptionKind::Bool => &[("true", ""), ("false", "")],
        OptionKind::Verbosity => &[
            ("brief", "Request and response lines, headers"),
            ("verbose", "Like --verbose"),
            ("debug", "Like --very-verbose: also the bodies and timings"),
        ],
        OptionKind::Tls => &[("1.0", ""), ("1.1", ""), ("1.2", ""), ("1.3", "")],
        OptionKind::Duration => &[
            ("500ms", "Milliseconds"),
            ("2s", "Seconds"),
            ("1m", "Minutes"),
        ],
        OptionKind::Count => &[("-1", "Unlimited"), ("0", ""), ("3", "")],
        _ => &[],
    };
    values
        .iter()
        .enumerate()
        .map(|(i, (v, d))| CompletionItem {
            label: (*v).to_string(),
            kind: Some(CompletionItemKind::VALUE),
            detail: (!d.is_empty()).then(|| (*d).to_string()),
            sort_text: Some(format!("{i:02}")),
            ..Default::default()
        })
        .collect()
}

// ---------------------------------------------------------------------------------------------
// Hover

/// Hover text for the Hurl keyword under byte `col` of `line`, given the section the line is
/// in (`"[Asserts]"`…; `None` outside sections).
pub fn hover(line: &str, col: usize, section: Option<&str>) -> Option<String> {
    let trimmed = line.trim();
    // Section header.
    if let Some(name) = trimmed.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return self::section(name).map(section_markdown);
    }
    // Function in a template: {{newUuid}}.
    if let Some(f) = template_function_at(line, col) {
        return Some(function_markdown(f));
    }
    // Multiline string type: ```json
    if let Some(kind) = trimmed.strip_prefix("```") {
        let kind = kind.trim();
        if let Some((_, desc)) = MULTILINE_TYPES.iter().find(|(n, _)| *n == kind) {
            return Some(format!(
                "**```{kind}** multiline string\n\n{desc}\n\n[Hurl docs](https://hurl.dev/docs/request.html#multiline-string-body)"
            ));
        }
    }
    match section {
        Some("[Options]") => {
            let (key, _) = line.split_once(':')?;
            let start = line.len() - line.trim_start().len();
            if col < start || col > key.len() {
                return None;
            }
            option(key.trim()).map(option_markdown)
        }
        Some("[Asserts]") | Some("[Captures]") => {
            let capture = section == Some("[Captures]");
            let tokens = tokenize(line);
            let roles = roles(&tokens, capture);
            let k = tokens.iter().position(|t| col >= t.start && col < t.end)?;
            let text = tokens[k].text.as_str();
            match roles.get(k)? {
                Role::Query => query(text).map(query_markdown),
                Role::Filter => filter(text).map(filter_markdown),
                Role::Predicate => predicate(text).map(predicate_markdown),
                Role::Not => Some("**not** negates the predicate that follows.".to_string()),
                Role::Redact => Some(
                    "**redact** keeps the captured value out of logs and reports, like a `--secret`.\n\n[Hurl docs](https://hurl.dev/docs/capturing-response.html#redacting-secrets)"
                        .to_string(),
                ),
                Role::Argument if k > 0 && tokens[k - 1].text == "certificate" => {
                    let attr = text.trim_matches('"');
                    certificate_attribute(attr)
                        .map(|d| format!("**certificate \"{attr}\"**\n\n{d}"))
                }
                _ => None,
            }
        }
        _ => None,
    }
}

pub const CERTIFICATE_ATTRIBUTES: &[(&str, &str)] = &[
    ("Subject", "The certificate subject, like `CN=example.org`."),
    (
        "Issuer",
        "The certificate issuer, like `C=US, O=Let's Encrypt, CN=R3`.",
    ),
    (
        "Start-Date",
        "Start of validity, a date: compare with `daysBeforeNow`.",
    ),
    (
        "Expire-Date",
        "End of validity, a date: `certificate \"Expire-Date\" daysAfterNow > 15`.",
    ),
    ("Serial-Number", "The serial number, as hex."),
    (
        "Subject-Alt-Name",
        "Subject alternative names, like `DNS:example.org, DNS:www.example.org`.",
    ),
    ("Value", "The certificate itself, PEM encoded."),
];

fn certificate_attribute(name: &str) -> Option<&'static str> {
    CERTIFICATE_ATTRIBUTES
        .iter()
        .find(|(n, _)| *n == name)
        .map(|(_, d)| *d)
}

fn template_function_at(line: &str, col: usize) -> Option<&'static FunctionSpec> {
    let mut from = 0;
    while let Some(open) = line[from..].find("{{") {
        let start = from + open;
        let end = line[start..].find("}}").map(|e| start + e + 2)?;
        if col >= start && col < end {
            return function(line[start + 2..end - 2].trim());
        }
        from = end;
    }
    None
}

// ---------------------------------------------------------------------------------------------
// Diagnostics

/// An older keyword the parser still accepts: (1-based line, 1-based column start, end,
/// old, new, what it is: "filter" or "predicate").
pub type Deprecated = (
    usize,
    usize,
    usize,
    &'static str,
    &'static str,
    &'static str,
);

/// Older keywords the parser still accepts, with their replacement.
pub fn deprecated_keywords(file: &hurl_core::ast::HurlFile) -> Vec<Deprecated> {
    use hurl_core::ast::visit::{walk_filter, walk_predicate, Visitor};
    use hurl_core::ast::{Filter, FilterValue, Predicate, PredicateFuncValue};
    struct V(Vec<Deprecated>);
    impl Visitor for V {
        fn visit_predicate(&mut self, p: &Predicate) {
            if let PredicateFuncValue::Include { .. } = p.predicate_func.value {
                let start = p.predicate_func.source_info.start;
                let (old, new) = ("includes", "contains");
                self.0.push((
                    start.line,
                    start.column,
                    start.column + old.len(),
                    old,
                    new,
                    "predicate",
                ));
            }
            walk_predicate(self, p);
        }
        fn visit_filter(&mut self, f: &Filter) {
            let (old, new) = match f.value {
                FilterValue::Decode { .. } => ("decode", "charsetDecode"),
                FilterValue::Format { .. } => ("format", "dateFormat"),
                _ => return walk_filter(self, f),
            };
            let start = f.source_info.start;
            self.0.push((
                start.line,
                start.column,
                start.column + old.len(),
                old,
                new,
                "filter",
            ));
            walk_filter(self, f);
        }
    }
    let mut v = V(Vec::new());
    hurl_core::ast::visit::walk_hurl_file(&mut v, file);
    v.0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn labels(items: &[CompletionItem]) -> Vec<String> {
        items.iter().map(|i| i.label.clone()).collect()
    }

    /// Every catalog entry must parse with the pinned hurl_core: no keyword that Hurl
    /// would reject (like the old `equals`/`notEquals`, or `getEnv` before Hurl 9).
    #[test]
    fn spec_every_entry_parses_with_hurl_core() {
        let strip = |s: &str| -> String {
            // Snippet to text: ${1:x} -> x, ${1|a,b|} -> a, $1 -> "1"-ish placeholder.
            let re = regex::Regex::new(r"\$\{\d+:([^}]*)\}").unwrap();
            let s = re.replace_all(s, "$1").to_string();
            let re = regex::Regex::new(r"\$\{\d+\|([^,|]*)[^}]*\}").unwrap();
            let s = re.replace_all(&s, "$1").to_string();
            s.replace("\\$", "$")
                .replace("\\\\", "\\")
                .replace("\"$1\"", "\"x\"")
                .replace("$1", "1")
                .replace("$2", "2")
        };
        let mut file = String::from("GET http://localhost\n[Options]\n");
        for o in OPTIONS {
            file.push_str(o.example);
            file.push('\n');
        }
        file.push_str("HTTP 200\n[Captures]\n");
        for (i, q) in QUERIES.iter().enumerate() {
            file.push_str(&format!("c{i}: {}\n", strip(q.snippet)));
        }
        file.push_str("c_redact: header \"x\" redact\n[Asserts]\n");
        for f in FILTERS {
            file.push_str(&format!("body {} exists\n", strip(f.snippet)));
        }
        for p in PREDICATES {
            let s = strip(p.snippet);
            file.push_str(&format!("body {s}\nbody not {s}\n"));
        }
        for f in FUNCTIONS {
            file.push_str(&format!("body == \"{{{{{}}}}}\"\n", f.name));
        }
        if let Err(e) = hurl_core::parser::parse_hurl_file(&file) {
            let line = file.lines().nth(e.pos.line - 1).unwrap_or_default();
            panic!(
                "line {} does not parse: {line:?} ({:?})",
                e.pos.line, e.kind
            );
        }
    }

    /// Every keyword of the Hurl 8.1 grammar is in the catalog.
    #[test]
    fn spec_covers_the_grammar() {
        let options = "aws-sigv4 cacert cert key compressed connect-to connect-timeout delay digest fail-with-body location location-trusted header http1.0 http1.1 http2 http2-prior-knowledge http3 insecure ipv4 ipv6 limit-rate max-redirs max-time negotiate netrc netrc-file netrc-optional no-header no-jsonpath-coercion ntlm output path-as-is pinnedpubkey proxy repeat resolve retry retry-interval skip tls-max tls-min unix-socket user variable verbose verbosity very-verbose";
        for o in options.split(' ') {
            assert!(option(o).is_some(), "option {o}");
        }
        let queries = "status version url ip header certificate cookie body xpath jsonpath regex variable duration bytes rawbytes sha256 md5 redirects";
        for q in queries.split(' ') {
            assert!(query(q).is_some(), "query {q}");
        }
        let predicates = "== != > >= < <= startsWith endsWith contains includes matches exists isBoolean isCollection isDate isEmpty isFloat isInteger isIpv4 isIpv6 isIsoDate isList isNumber isObject isString isUuid";
        for p in predicates.split(' ') {
            assert!(predicate(p).is_some(), "predicate {p}");
        }
        let filters = "base64Decode base64Encode base64UrlSafeDecode base64UrlSafeEncode charsetDecode count daysAfterNow daysBeforeNow decode first format dateFormat htmlEscape htmlUnescape jsonpath last location nth regex replace replaceRegex split toDate toFloat toHex toInt toString urlDecode urlEncode urlQueryParam utf8Decode utf8Encode xpath";
        for f in filters.split(' ') {
            assert!(filter(f).is_some(), "filter {f}");
        }
        for s in "Query QueryStringParams Form FormParams Multipart MultipartFormData Cookies BasicAuth Options Captures Asserts".split(' ') {
            assert!(section(s).is_some(), "section {s}");
        }
        assert_eq!(FUNCTIONS.len(), 2);
        // In the grammar, rejected by the 8.1 parser.
        assert!(option("variables-file").is_none());
    }

    /// The catalog was generated from the docs of the Hurl the binaries embed.
    #[test]
    fn spec_matches_the_embedded_hurl() {
        assert_eq!(HURL_DOCS_VERSION, hurl_embedded::HURL_VERSION.trim());
    }

    #[test]
    fn spec_deprecated_keywords_found() {
        let file = hurl_core::parser::parse_hurl_file(
            "GET http://x\nHTTP 200\n[Asserts]\nbytes decode \"utf-8\" == \"a\"\njsonpath \"$.d\" toDate \"%Y\" format \"%m\" == \"01\"\njsonpath \"$.n\" not includes 1\n",
        )
        .unwrap();
        let found = deprecated_keywords(&file);
        assert_eq!(
            found,
            vec![
                (4, 7, 13, "decode", "charsetDecode", "filter"),
                (5, 28, 34, "format", "dateFormat", "filter"),
                (6, 20, 28, "includes", "contains", "predicate")
            ]
        );
    }

    /// Every assert and capture line in the Hurl docs reads with no unknown token:
    /// `HURL_DOCS=/path/to/hurl/docs cargo test -p hurl-lsp spec_docs -- --ignored`.
    #[test]
    #[ignore]
    fn spec_docs_lines_read_without_unknown_tokens() {
        let dir = std::env::var("HURL_DOCS").expect("HURL_DOCS");
        let block = regex::Regex::new(r"(?s)```hurl\n(.*?)\n```").unwrap();
        let (mut lines, mut bad) = (0, Vec::new());
        for f in std::fs::read_dir(dir).unwrap().flatten() {
            let text = std::fs::read_to_string(f.path()).unwrap_or_default();
            for m in block.captures_iter(&text) {
                let mut section = "";
                for line in m[1].lines() {
                    let t = line.trim();
                    if t.starts_with('[') && t.ends_with(']') {
                        section = if t == "[Asserts]" || t == "[Captures]" {
                            t
                        } else {
                            ""
                        };
                        continue;
                    }
                    if t.is_empty()
                        || t.starts_with('#')
                        || t.starts_with("HTTP")
                        || t.starts_with("```")
                        || section.is_empty()
                    {
                        continue;
                    }
                    if t.split_whitespace()
                        .next()
                        .is_some_and(|w| w.chars().all(|c| c.is_ascii_uppercase()))
                    {
                        section = "";
                        continue;
                    }
                    lines += 1;
                    let toks = tokenize(t);
                    let r = roles(&toks, section == "[Captures]");
                    if r.contains(&Role::Unknown) {
                        bad.push(format!("{section} {t:?} {r:?}"));
                    }
                }
            }
        }
        assert!(
            bad.is_empty(),
            "{lines} lines, {} misread:\n{}",
            bad.len(),
            bad.join("\n")
        );
        assert!(lines > 200, "{lines}");
    }

    #[test]
    fn spec_arity() {
        assert_eq!(arity(query("jsonpath").unwrap().snippet), 1);
        assert_eq!(arity(query("status").unwrap().snippet), 0);
        assert_eq!(arity(query("certificate").unwrap().snippet), 1);
        assert_eq!(arity(filter("replace").unwrap().snippet), 2);
        assert_eq!(arity(filter("replaceRegex").unwrap().snippet), 2);
        assert_eq!(arity(filter("nth").unwrap().snippet), 1);
        assert_eq!(arity(filter("count").unwrap().snippet), 0);
    }

    #[test]
    fn spec_tokenize_keeps_strings_and_literals_whole() {
        let t = tokenize(r#"jsonpath "$.a b" replaceRegex /\d +/ "x y" == hex,01 02; # c"#);
        let texts: Vec<_> = t.iter().map(|t| t.text.as_str()).collect();
        assert_eq!(
            texts,
            vec![
                "jsonpath",
                r#""$.a b""#,
                "replaceRegex",
                r"/\d +/",
                r#""x y""#,
                "==",
                "hex,01 02;"
            ]
        );
    }

    #[test]
    fn spec_roles_by_position() {
        let t = tokenize(r#"regex "(\\d+)" regex "x" location == "y""#);
        assert_eq!(
            roles(&t, false),
            vec![
                Role::Query,
                Role::Argument,
                Role::Filter,
                Role::Argument,
                Role::Filter,
                Role::Predicate,
                Role::Value
            ]
        );
        let t = tokenize(r#"token: header "Authorization" split " " nth 1 redact"#);
        assert_eq!(
            roles(&t, true),
            vec![
                Role::CaptureName,
                Role::Query,
                Role::Argument,
                Role::Filter,
                Role::Argument,
                Role::Filter,
                Role::Argument,
                Role::Redact
            ]
        );
        let t = tokenize(r#"jsonpath "$.a" not isEmpty"#);
        assert_eq!(
            roles(&t, false),
            vec![Role::Query, Role::Argument, Role::Not, Role::Predicate]
        );
    }

    #[test]
    fn spec_assert_completion_follows_the_line() {
        let at = |l: &str| labels(&line_items(l, l.len(), false));
        let start = at("");
        assert!(start.contains(&"jsonpath".to_string()) && !start.contains(&"count".to_string()));
        let partial = at("json");
        assert!(partial.contains(&"jsonpath".to_string()));
        // Query argument still missing: nothing.
        assert!(at("jsonpath ").is_empty());
        assert!(at("jsonpath \"$.a").is_empty());
        // After the query: filters and predicates, no queries.
        let after = at("jsonpath \"$.a\" ");
        assert!(after.contains(&"count".to_string()));
        assert!(after.contains(&"==".to_string()));
        assert!(after.contains(&"not".to_string()));
        assert!(!after.contains(&"status".to_string()));
        assert!(!after.contains(&"equals".to_string()));
        // Filter argument missing.
        assert!(at("jsonpath \"$.a\" split ").is_empty());
        assert!(at("jsonpath \"$.a\" replace \"a\" ").is_empty());
        assert!(!at("jsonpath \"$.a\" replace \"a\" \"b\" ").is_empty());
        // After `not`: predicates only.
        let not = at("jsonpath \"$.a\" not ");
        assert!(
            not.contains(&"isEmpty".to_string())
                && !not.contains(&"count".to_string())
                && !not.contains(&"not".to_string())
        );
        // After a predicate: nothing.
        assert!(at("status == ").is_empty());
        assert!(at("jsonpath \"$.a\" isEmpty ").is_empty());
        // `status ` takes no argument.
        assert!(at("status ").contains(&"==".to_string()));
    }

    #[test]
    fn spec_capture_completion_follows_the_line() {
        let at = |l: &str| labels(&line_items(l, l.len(), true));
        assert!(at("tok").is_empty());
        assert!(at("token: ").contains(&"header".to_string()));
        let after = at("token: header \"X\" ");
        assert!(after.contains(&"redact".to_string()) && after.contains(&"split".to_string()));
        assert!(!after.contains(&"==".to_string()));
        assert!(at("token: header \"X\" redact ").is_empty());
    }

    #[test]
    fn spec_option_completion_names_then_values() {
        let names = labels(&option_line_items("", 0));
        for o in [
            "tls-min",
            "no-header",
            "verbosity",
            "http2-prior-knowledge",
            "digest",
            "fail-with-body",
        ] {
            assert!(names.contains(&o.to_string()), "{o}");
        }
        assert_eq!(
            labels(&option_line_items("verbosity: ", 11)),
            vec!["brief", "verbose", "debug"]
        );
        assert_eq!(
            labels(&option_line_items("insecure: ", 10)),
            vec!["true", "false"]
        );
        assert!(labels(&option_line_items("tls-max: ", 9)).contains(&"1.3".to_string()));
        assert!(option_line_items("proxy: ", 7).is_empty());
    }

    #[test]
    fn spec_hover_by_role() {
        let h = |l: &str, word: &str, sec: Option<&str>| hover(l, l.find(word).unwrap(), sec);
        let line = r#"regex "(\\d+)" regex "x" location == "y""#;
        assert!(h(line, "regex", Some("[Asserts]"))
            .unwrap()
            .contains("query"));
        let second = line.rfind("regex").unwrap();
        assert!(hover(line, second, Some("[Asserts]"))
            .unwrap()
            .contains("filter"));
        assert!(h(line, "location", Some("[Asserts]"))
            .unwrap()
            .contains("filter"));
        assert!(h("location: true", "location", Some("[Options]"))
            .unwrap()
            .contains("option"));
        assert!(h("tls-min: 1.2", "tls", Some("[Options]"))
            .unwrap()
            .contains("--tls-min"));
        assert!(h("[QueryStringParams]", "Query", None)
            .unwrap()
            .contains("[Query]"));
        assert!(h("id: {{newUuid}}", "new", Some("[Form]"))
            .unwrap()
            .contains("UUID"));
        assert!(h("```graphql", "graphql", None)
            .unwrap()
            .contains("GraphQL"));
        assert!(h("t: header \"x\" redact", "redact", Some("[Captures]"))
            .unwrap()
            .contains("secret"));
        assert!(h(
            r#"certificate "Expire-Date" daysAfterNow > 15"#,
            "Expire",
            Some("[Asserts]")
        )
        .unwrap()
        .contains("validity"));
        assert!(h(
            "jsonpath \"$.a\" format \"%Y\" == \"x\"",
            "format",
            Some("[Asserts]")
        )
        .unwrap()
        .contains("dateFormat"));
        // Not a keyword in a header value.
        assert!(h("X-Regex: regex", "regex", None).is_none());
    }
}
