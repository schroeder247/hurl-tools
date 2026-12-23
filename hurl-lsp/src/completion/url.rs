//! The URL of a request: variables, paths that other requests use, and the API's endpoints.

use super::{edit, item};
use crate::query_params::{self, Operation};
use crate::text::{byte_col, utf16_col, VAR_REGEX};
use crate::variables::VariableInfo;
use crate::HurlLanguageServer;
use hurl_project::requests::{begun_request_lines, METHODS};
use std::collections::HashMap;
use std::path::Path;
use tower_lsp::lsp_types::*;

/// A variable with one of these in its name is likely the start of a URL.
const URL_WORDS: &[&str] = &[
    "host", "url", "base", "api", "endpoint", "server", "domain", "uri", "http", "https",
];

/// Filter text of a variable that only `{{`, not a plain word, may complete to.
pub(super) const ONLY_BRACES: &str = "{{";

fn sounds_like_url(name: &str) -> bool {
    let name = name.to_lowercase();
    URL_WORDS.iter().any(|word| name.contains(word))
}

fn variables_in(url: &str) -> impl Iterator<Item = String> + '_ {
    VAR_REGEX.captures_iter(url).map(|c| c[1].to_string())
}

/// The request line of another request in the file.
struct Other<'a> {
    url: &'a str,
    method: &'a str,
    /// 1-based.
    line: usize,
}

impl Other<'_> {
    /// From the first slash, without the query.
    fn path(&self) -> Option<&str> {
        let path = &self.url[self.url.find('/')?..];
        Some(&path[..path.find([' ', '?']).unwrap_or(path.len())])
    }
}

fn other_requests<'a>(lines: &[&'a str], line: usize) -> Vec<Other<'a>> {
    begun_request_lines(lines)
        .into_iter()
        .filter(|l| *l != line)
        .filter_map(|l| {
            let (method, url) = lines[l].trim().split_once([' ', '\t'])?;
            Some(Other {
                url: url.trim(),
                method,
                line: l + 1,
            })
        })
        .collect()
}

/// How the other requests' URLs go on from `typed`, each once.
fn path_items(typed: &str, others: &[Other]) -> Vec<CompletionItem> {
    let slash_typed = typed.ends_with('/');
    let mut paths: Vec<(&str, &Other)> = Vec::new();
    for other in others {
        let Some(path) = other.path() else { continue };
        let rest = (!typed.is_empty())
            .then(|| other.url.strip_prefix(typed))
            .flatten()
            .filter(|rest| !rest.starts_with(' '));
        // After the host, any path fits.
        let whole = (typed.ends_with("}}") || typed.ends_with("}}/")).then_some(path);
        for text in [rest, whole].into_iter().flatten() {
            let text = match text.strip_prefix('/') {
                Some(after) if slash_typed => after,
                _ => text,
            };
            if !text.is_empty() && !paths.iter().any(|(p, _)| *p == text) {
                paths.push((text, other));
            }
        }
    }
    paths
        .into_iter()
        .map(|(path, other)| CompletionItem {
            sort_text: Some(format!("1{path}")),
            ..item(
                path,
                CompletionItemKind::REFERENCE,
                format!("(endpoint) [{} line {}]", other.method, other.line),
            )
        })
        .collect()
}

/// URL variables first, then the others, then those already in this URL.
fn variable_items(
    vars: &HashMap<String, VariableInfo>,
    typed: &str,
    others: &[Other],
    filter: Option<&str>,
) -> Vec<CompletionItem> {
    let typed_vars: Vec<String> = variables_in(typed).collect();
    let mut first_use: HashMap<String, &Other> = HashMap::new();
    for other in others {
        for name in variables_in(other.url) {
            first_use.entry(name).or_insert(other);
        }
    }
    vars.iter()
        .map(|(name, info)| {
            let detail = HurlLanguageServer::format_var_detail(info);
            let (rank, detail) = if typed_vars.contains(name) {
                (3, format!("{detail} (in url)"))
            } else if let Some(o) = first_use.get(name) {
                let used = format!("[{} line {}]", o.method, o.line);
                (0, format!("{detail} (used in) {used}"))
            } else if sounds_like_url(name) {
                (0, format!("{detail} (url var)"))
            } else {
                (2, detail)
            };
            CompletionItem {
                sort_text: Some(format!("{rank}{name}")),
                filter_text: filter.map(str::to_string),
                ..item(
                    format!("{{{{{name}}}}}"),
                    CompletionItemKind::VARIABLE,
                    detail,
                )
            }
        })
        .collect()
}

/// The endpoints of synced descriptions (`.hurl/schemas/operations.json`), as
/// `{{host}}/pets/${1:petId}` over `range`.
fn endpoint_items(
    root: &Path,
    vars: &HashMap<String, VariableInfo>,
    method: &str,
    typed: &str,
    range: Range,
) -> Vec<CompletionItem> {
    let base = ["host", "base_url", "baseUrl", "url", "api"]
        .into_iter()
        .find(|n| vars.contains_key(*n))
        .or_else(|| vars.keys().map(String::as_str).find(|k| sounds_like_url(k)))
        .unwrap_or("host");
    // A host variable that is already typed stays.
    let typed = typed.trim();
    let typed_host = VAR_REGEX
        .captures(typed)
        .filter(|c| c.get(0).is_some_and(|m| m.start() == 0))
        .map(|c| c[1].to_string())
        .filter(|name| vars.contains_key(name));
    query_params::operations(root)
        .iter()
        .filter(|op| method.is_empty() || op.method == method)
        .map(|op| {
            let host = typed_host
                .as_deref()
                .or(op.host_variable.as_deref())
                .unwrap_or(base);
            endpoint_item(op, host, typed, range)
        })
        .collect()
}

fn endpoint_item(op: &Operation, host: &str, typed: &str, range: Range) -> CompletionItem {
    let mut n = 0;
    let path = op
        .path
        .split('/')
        .map(
            |part| match part.strip_prefix('{').and_then(|x| x.strip_suffix('}')) {
                Some(name) => {
                    n += 1;
                    format!("${{{n}:{name}}}")
                }
                None => part.replace('$', "\\$"),
            },
        )
        .collect::<Vec<_>>()
        .join("/");
    // What was typed decides what the popup matches against (Neovim filters the typed
    // text by prefix): the host variable, the path, or the path without its slash. The
    // host always goes in.
    let filter = if typed.starts_with("{{") {
        format!("{{{{{host}}}}}{}", op.path)
    } else if typed.starts_with('/') || typed.is_empty() {
        op.path.clone()
    } else {
        op.path.trim_start_matches('/').to_string()
    };
    CompletionItem {
        label_details: Some(CompletionItemLabelDetails {
            detail: None,
            description: Some(op.summary.clone().unwrap_or_else(|| op.id.clone())),
        }),
        filter_text: Some(filter),
        sort_text: Some(format!("0{}", op.path)),
        insert_text_format: Some(InsertTextFormat::SNIPPET),
        text_edit: edit(range, format!("{{{{{host}}}}}{path}")),
        ..item(
            op.path.clone(),
            CompletionItemKind::REFERENCE,
            format!("{} {{{{{host}}}}}{} (API)", op.method, op.path),
        )
    }
}

impl HurlLanguageServer {
    /// `by_character`: the list opened because of a character such as `/`, not on request.
    pub(super) async fn url_items(
        &self,
        uri: &Url,
        content: &str,
        position: Position,
        by_character: bool,
    ) -> Vec<CompletionItem> {
        let vars = self.get_variables(uri).await;
        let lines: Vec<&str> = content.lines().collect();
        let line = lines.get(position.line as usize).copied().unwrap_or("");
        let col = byte_col(line, position.character);
        let before = &line[..col];
        let typed = METHODS
            .iter()
            .find(|m| before.trim().to_uppercase().starts_with(*m))
            .map(|m| before.trim()[m.len()..].trim_start())
            .unwrap_or("");
        let others = other_requests(&lines, position.line as usize);

        // Past the start of the URL, a plain word is text: `/token` and Enter must not
        // become `/{{token}}`. There, variables are listed on request.
        let past_start = typed.contains(['/', '?', '=', '&']);
        let mut items = Vec::new();
        if !(past_start && by_character) {
            let filter = past_start.then_some(ONLY_BRACES);
            items.extend(variable_items(&vars, typed, &others, filter));
        }
        items.extend(path_items(typed, &others));

        // Endpoints only while writing the URL at the end of the line, not inside a
        // variable or in front of an existing URL (the edit would leave the rest behind).
        let in_variable = typed.matches("{{").count() > typed.matches("}}").count();
        if line[col..].trim().is_empty() && !in_variable {
            if let Some(root) = self.get_workspace_root(uri) {
                let method = before.split_whitespace().next().unwrap_or("");
                let range = Range {
                    start: Position::new(position.line, utf16_col(line, col - typed.len())),
                    end: position,
                };
                let method = method.to_uppercase();
                items.extend(endpoint_items(&root, &vars, &method, typed, range));
            }
        }
        items
    }
}
