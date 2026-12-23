//! Items that depend on where the cursor is, not on the project: methods, headers, sections,
//! status codes, and the start of a body.

use super::{edit, item, on_line, snippet};
use crate::spec;
use crate::text::byte_col;
use crate::vocabulary::{
    COMMON_HEADERS, HTTP_STATUS_CODES, REQUEST_SECTIONS, RESPONSE_SECTIONS, SNIPPETS,
};
use hurl_project::requests::{begins_request, METHODS};
use tower_lsp::lsp_types::*;

const HTTP_VERSIONS: &[&str] = &["HTTP/1.0", "HTTP/1.1", "HTTP/2", "HTTP/3"];

/// Each entry of a table of `(name, description)`.
pub(super) fn described(table: &[(&str, &str)], kind: CompletionItemKind) -> Vec<CompletionItem> {
    table
        .iter()
        .map(|(name, desc)| item(*name, kind, *desc))
        .collect()
}

/// The names of certificate fields, quoted.
pub(super) fn quoted(table: &[(&str, &str)]) -> Vec<CompletionItem> {
    table
        .iter()
        .map(|(name, desc)| item(format!("\"{name}\""), CompletionItemKind::PROPERTY, *desc))
        .collect()
}

/// `HTTP`, and each version so that they filter as the user types.
fn response_line() -> impl Iterator<Item = CompletionItem> {
    let any = CompletionItem {
        insert_text: Some("HTTP ".to_string()),
        ..item(
            "HTTP",
            CompletionItemKind::KEYWORD,
            "HTTP response (any version)",
        )
    };
    std::iter::once(any).chain(HTTP_VERSIONS.iter().map(|version| CompletionItem {
        insert_text: Some(format!("{version} ")),
        ..item(
            *version,
            CompletionItemKind::KEYWORD,
            "HTTP response with version",
        )
    }))
}

/// The snippets to `keep`, with `sort` in front of their sort text.
fn snippets(
    sort: &'static str,
    keep: impl Fn(&str) -> bool,
) -> impl Iterator<Item = CompletionItem> {
    SNIPPETS
        .iter()
        .filter(move |(trigger, ..)| keep(trigger))
        .map(move |(trigger, label, text, doc)| CompletionItem {
            documentation: Some(Documentation::String(doc.to_string())),
            sort_text: Some(format!("{sort}{trigger}")),
            ..snippet(format!("snippet: {trigger}"), *label, *text)
        })
}

/// Common headers, by how often they are used. Accepting one lists its values.
fn headers(sort: &'static str) -> impl Iterator<Item = CompletionItem> {
    COMMON_HEADERS
        .iter()
        .map(move |(header, desc, example, priority)| CompletionItem {
            documentation: Some(Documentation::String(example.to_string())),
            insert_text: Some(format!("{header}: ")),
            sort_text: Some(format!("{sort}{priority}{header}")),
            command: Some(Command {
                title: "Trigger completion".to_string(),
                command: "editor.action.triggerSuggest".to_string(),
                arguments: None,
            }),
            ..item(*header, CompletionItemKind::FIELD, *desc)
        })
}

/// The start of a line outside any request.
pub(super) fn line_start() -> Vec<CompletionItem> {
    let mut items: Vec<_> = METHODS
        .iter()
        .map(|method| CompletionItem {
            insert_text: Some(format!("{method} ")),
            ..item(*method, CompletionItemKind::KEYWORD, "HTTP method")
        })
        .collect();
    items.extend(response_line());
    items.extend(described(REQUEST_SECTIONS, CompletionItemKind::MODULE));
    items.extend(described(RESPONSE_SECTIONS, CompletionItemKind::MODULE));
    items.extend(snippets("~", |_| true));
    items
}

pub(super) fn http_version() -> Vec<CompletionItem> {
    HTTP_VERSIONS
        .iter()
        .chain(&["HTTP"])
        .map(|version| CompletionItem {
            insert_text: Some(format!("{version} ")),
            ..item(*version, CompletionItemKind::CONSTANT, "HTTP version")
        })
        .collect()
}

/// Inside `[`: replaces from the bracket through an auto-closed `]` right after the cursor.
pub(super) fn section(content: &str, position: Position) -> Vec<CompletionItem> {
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
    let range = on_line(
        position.line,
        start_col,
        position.character + u32::from(closes),
    );
    // Under a status line, `[Asserts]` is what people want: it stays selected over
    // snippets that also match the typed letters.
    let above: Vec<&str> = content.lines().take(position.line as usize).collect();
    let in_response = above
        .iter()
        .rev()
        .take_while(|l| !begins_request(l))
        .any(|l| l.trim_start().starts_with("HTTP"));
    REQUEST_SECTIONS
        .iter()
        .chain(RESPONSE_SECTIONS)
        .map(|(section, desc)| CompletionItem {
            sort_text: Some(format!("0{section}")),
            preselect: (in_response && *section == "[Asserts]").then_some(true),
            filter_text: Some(section.to_string()),
            text_edit: edit(range, *section),
            ..item(*section, CompletionItemKind::MODULE, *desc)
        })
        .collect()
}

pub(super) fn http_status() -> Vec<CompletionItem> {
    let mut items: Vec<_> = HTTP_STATUS_CODES
        .iter()
        .map(|(code, name, desc)| CompletionItem {
            documentation: Some(Documentation::String(desc.to_string())),
            sort_text: Some(format!("0{code:03}")),
            ..item(code.to_string(), CompletionItemKind::VALUE, *name)
        })
        .collect();
    items.push(CompletionItem {
        documentation: Some(Documentation::String(
            "Match any HTTP status code".to_string(),
        )),
        sort_text: Some("0000".to_string()),
        ..item("*", CompletionItemKind::VALUE, "Any status code")
    });
    // After the codes: a version, for `HTTP/1.1 200`.
    items.extend(HTTP_VERSIONS.iter().map(|version| CompletionItem {
        documentation: Some(Documentation::String(format!(
            "Use {version} followed by status code"
        ))),
        sort_text: Some(format!("1{version}")),
        ..item(
            *version,
            CompletionItemKind::CONSTANT,
            "HTTP version (replace HTTP)",
        )
    }));
    items
}

/// Under a request line: bodies, headers, sections, and the response line last.
pub(super) fn after_request() -> Vec<CompletionItem> {
    let sorted = |sort: &str, item: CompletionItem| CompletionItem {
        sort_text: Some(sort.to_string()),
        ..item
    };
    let mut items = vec![
        sorted(
            "!1",
            snippet("{...}", "JSON body", "{\n  \"${1:key}\": \"${2:value}\"\n}"),
        ),
        sorted(
            "!2",
            snippet("<...>", "XML body", "<${1:root}>\n  $0\n</${1:root}>"),
        ),
    ];
    items.extend(headers("0"));
    items.extend(REQUEST_SECTIONS.iter().map(|(section, desc)| {
        sorted(
            &format!("1{section}"),
            item(*section, CompletionItemKind::MODULE, *desc),
        )
    }));
    let bodies = [
        ("file,", "File body content", "file,${1:path};"),
        ("base64,", "Base64 encoded body", "base64,${1:SGVsbG8=};"),
        ("hex,", "Hex encoded body", "hex,${1:content};"),
    ];
    items.extend(bodies.map(|(keyword, desc, text)| CompletionItem {
        kind: Some(CompletionItemKind::KEYWORD),
        sort_text: Some(format!("1z{keyword}")),
        ..snippet(keyword, desc, text)
    }));
    items.push(CompletionItem {
        insert_text: Some("HTTP ".to_string()),
        sort_text: Some("2HTTP".to_string()),
        ..item(
            "HTTP",
            CompletionItemKind::KEYWORD,
            "Start response assertions",
        )
    });
    items
}

/// Under a response line: its sections, or a new request.
pub(super) fn after_response() -> Vec<CompletionItem> {
    let mut items: Vec<_> = RESPONSE_SECTIONS
        .iter()
        .map(|(section, desc)| CompletionItem {
            sort_text: Some(format!("0{section}")),
            ..item(*section, CompletionItemKind::MODULE, *desc)
        })
        .collect();
    items.extend(METHODS.iter().map(|method| CompletionItem {
        insert_text: Some(format!("{method} ")),
        sort_text: Some(format!("1{method}")),
        ..item(*method, CompletionItemKind::KEYWORD, "Start new request")
    }));
    items.extend(snippets("2", |trigger| {
        ["get", "post", "put", "patch", "delete", "example"]
            .iter()
            .any(|p| trigger.starts_with(p))
    }));
    items
}

/// Among the headers of a request: more headers, the response line, or a section.
pub(super) fn in_headers(content: &str, position: Position) -> Vec<CompletionItem> {
    let mut items: Vec<_> = headers("").collect();
    items.extend(response_line());
    // A `[` that is already typed is replaced, not doubled.
    let line = content.lines().nth(position.line as usize).unwrap_or("");
    let bracket = line
        .trim_start()
        .starts_with('[')
        .then(|| line.find('[').unwrap_or(0) as u32);
    items.extend(
        REQUEST_SECTIONS
            .iter()
            .map(|(section, desc)| CompletionItem {
                text_edit: bracket.and_then(|col| {
                    edit(on_line(position.line, col, position.character), *section)
                }),
                ..item(*section, CompletionItemKind::MODULE, *desc)
            }),
    );
    items
}

/// What a line of `[Captures]`, `[Asserts]` or `[Options]` is made of.
#[derive(Clone, Copy)]
pub(super) enum Line {
    Capture,
    Assert,
    Option,
}

/// Reads the line token by token: what comes next depends on what is there.
pub(super) fn section_line(content: &str, position: Position, kind: Line) -> Vec<CompletionItem> {
    let line = content.lines().nth(position.line as usize).unwrap_or("");
    let col = byte_col(line, position.character);
    match kind {
        Line::Option => spec::option_line_items(line, col),
        Line::Capture => spec::line_items(line, col, true),
        Line::Assert => spec::line_items(line, col, false),
    }
}

pub(super) fn xml_body() -> Vec<CompletionItem> {
    vec![
        snippet(
            "<element></element>",
            "XML element",
            "<${1:element}>$0</${1:element}>",
        ),
        snippet("<element />", "Self-closing element", "<${1:element} />"),
        snippet(
            "<element attr=\"\">",
            "Element with attribute",
            "<${1:element} ${2:attr}=\"${3:value}\">$0</${1:element}>",
        ),
        snippet("<!-- comment -->", "XML comment", "<!-- $0 -->"),
        snippet("<![CDATA[]]>", "CDATA section", "<![CDATA[$0]]>"),
        snippet(
            "<?xml version=\"1.0\"?>",
            "XML declaration",
            "<?xml version=\"1.0\" encoding=\"${1:UTF-8}\"?>",
        ),
    ]
}

/// After the `<` that starts a body, which the edit replaces.
pub(super) fn xml_body_start(position: Position) -> Vec<CompletionItem> {
    let range = on_line(position.line, 0, position.character);
    let element = "<${1:element}>$0</${1:element}>";
    let declaration = "<?xml version=\"1.0\" encoding=\"${1:UTF-8}\"?>\n<${2:root}>$0</${2:root}>";
    vec![
        CompletionItem {
            text_edit: edit(range, element),
            sort_text: Some("!0".to_string()),
            preselect: Some(true),
            ..snippet("<...> XML element", "Insert XML element", element)
        },
        CompletionItem {
            text_edit: edit(range, declaration),
            sort_text: Some("!1".to_string()),
            ..snippet(
                "<?xml ...?> XML declaration",
                "Insert XML declaration",
                declaration,
            )
        },
    ]
}

pub(super) fn raw_string_body() -> Vec<CompletionItem> {
    let mut items = vec![snippet("`text`", "Raw string (single line)", "`${1:text}`")];
    let multiline = [
        ("multiline", "", "Multiline string"),
        ("json", "json", "Multiline JSON string"),
        ("xml", "xml", "Multiline XML string"),
        ("base64", "base64", "Base64 encoded multiline"),
        ("hex", "hex", "Hex encoded multiline"),
    ];
    items.extend(multiline.map(|(name, language, detail)| {
        snippet(
            format!("```{name}```"),
            detail,
            format!("```{language}\n$0\n```"),
        )
    }));
    items
}
