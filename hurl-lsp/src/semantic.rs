//! Semantic tokens for .hurl files.
//!
//! The TextMate grammar colors almost everything. These tokens cover only what a grammar
//! cannot know from one line of text:
//!
//! * the role of a word on an assert or capture line: `jsonpath` and `regex` are queries
//!   at the start of the line but filters after it, and `count` is a filter;
//! * where a `{{variable}}` comes from: a capture earlier in this file (a value from a
//!   previous response) or the project's configuration (.env, settings, profiles);
//! * built-in functions such as `{{newUuid}}`.
//!
//! The token types are Hurl's own (`hurlQuery`, `hurlFilter`…), declared in the extension's
//! package.json without a super type and mapped by `semanticTokenScopes` to the same
//! TextMate scopes the grammar uses. A theme therefore colors a semantic token exactly as it
//! colors the grammar's token, and the palette measured in editors/vscode/syntaxes/README.md
//! holds with semantic highlighting on or off.

use std::collections::HashSet;

use tower_lsp::lsp_types::{
    SemanticToken, SemanticTokenModifier, SemanticTokenType, SemanticTokensLegend,
};

use crate::spec::{self, Role};
use crate::text::utf16_col;

pub const QUERY: u32 = 0;
pub const FILTER: u32 = 1;
pub const PREDICATE: u32 = 2;
pub const VARIABLE: u32 = 3;
pub const FUNCTION: u32 = 4;

/// Modifier bits.
pub const DECLARATION: u32 = 1 << 0;
pub const CAPTURED: u32 = 1 << 1;

pub fn legend() -> SemanticTokensLegend {
    SemanticTokensLegend {
        token_types: [
            "hurlQuery",
            "hurlFilter",
            "hurlPredicate",
            "hurlVariable",
            "hurlFunction",
        ]
        .into_iter()
        .map(SemanticTokenType::new)
        .collect(),
        token_modifiers: vec![
            SemanticTokenModifier::DECLARATION,
            SemanticTokenModifier::new("captured"),
        ],
    }
}

/// One token before delta encoding: line, UTF-16 start and length, type, modifiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Tok {
    pub line: u32,
    pub start: u32,
    pub len: u32,
    pub kind: u32,
    pub mods: u32,
}

fn is_request_line(t: &str) -> bool {
    let mut parts = t.splitn(2, char::is_whitespace);
    let method = parts.next().unwrap_or("");
    !method.is_empty()
        && method.bytes().all(|b| b.is_ascii_uppercase())
        && parts.next().is_some_and(|rest| !rest.trim().is_empty())
}

fn is_response_line(t: &str) -> bool {
    t == "HTTP"
        || t.starts_with("HTTP ")
        || t.starts_with("HTTP/") && t.contains(char::is_whitespace)
}

/// `[Name]` (with an optional trailing comment) → `Name`.
fn section_name(t: &str) -> Option<&str> {
    let t = t.split(" #").next().unwrap_or(t).trim_end();
    let inner = t.strip_prefix('[')?.strip_suffix(']')?;
    (!inner.is_empty() && inner.bytes().all(|b| b.is_ascii_alphabetic())).then_some(inner)
}

/// Byte ranges of the names inside `{{ name }}` on a line, outside a trailing comment.
fn template_names(line: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut from = 0;
    while let Some(open) = line[from..].find("{{").map(|i| from + i) {
        let Some(close) = line[open + 2..].find("}}").map(|i| open + 2 + i) else {
            break;
        };
        let inner = &line[open + 2..close];
        let lead = inner.len() - inner.trim_start().len();
        let name = inner.trim();
        let valid = !name.is_empty()
            && name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            && !name.as_bytes()[0].is_ascii_digit();
        if valid {
            let s = open + 2 + lead;
            out.push((s, s + name.len()));
        }
        from = close + 2;
    }
    out
}

/// Byte offset where a `#` comment starts on a line, ignoring `#` inside quotes,
/// backticks and templates. Hurl only treats `#` as a comment after whitespace or at the
/// start of a line.
fn comment_start(line: &str) -> usize {
    let b = line.as_bytes();
    let mut quote: Option<u8> = None;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        match quote {
            Some(q) => {
                if c == b'\\' {
                    i += 1;
                } else if c == q {
                    quote = None;
                }
            }
            None => {
                if c == b'"' || c == b'`' {
                    quote = Some(c);
                } else if b[i..].starts_with(b"{{") {
                    if let Some(e) = line[i + 2..].find("}}") {
                        i += e + 4;
                        continue;
                    }
                } else if c == b'#' && (i == 0 || b[i - 1] == b' ' || b[i - 1] == b'\t') {
                    return i;
                }
            }
        }
        i += 1;
    }
    b.len()
}

/// All semantic tokens of a document, in order.
pub fn tokens(content: &str) -> Vec<Tok> {
    let mut out = Vec::new();
    let mut captured: HashSet<String> = HashSet::new();
    let mut section: Option<String> = None;
    let mut in_fence = false;

    for (ln, line) in content.lines().enumerate() {
        let ln = ln as u32;
        let trimmed = line.trim();
        let mut push = |s: usize, e: usize, kind: u32, mods: u32| {
            let start = utf16_col(line, s);
            let end = utf16_col(line, e);
            if end > start {
                out.push(Tok {
                    line: ln,
                    start,
                    len: end - start,
                    kind,
                    mods,
                });
            }
        };

        if trimmed.starts_with("```") {
            // A fence line opens or closes a multiline string; ```json etc. only open.
            in_fence = !in_fence;
            continue;
        }
        let code = &line[..comment_start(line)];
        let mut line_toks: Vec<(usize, usize, u32, u32)> = Vec::new();

        if !in_fence && !trimmed.is_empty() && !trimmed.starts_with('#') {
            if is_request_line(trimmed) || is_response_line(trimmed) {
                section = None;
            } else if let Some(name) = section_name(trimmed) {
                section = Some(name.to_string());
            } else if matches!(section.as_deref(), Some("Asserts") | Some("Captures")) {
                let capture = section.as_deref() == Some("Captures");
                let toks = spec::tokenize(code);
                let roles = spec::roles(&toks, capture);
                for (t, role) in toks.iter().zip(roles) {
                    match role {
                        Role::CaptureName => {
                            let name = t.text.trim_end_matches(':');
                            captured.insert(name.to_string());
                            line_toks.push((t.start, t.start + name.len(), VARIABLE, DECLARATION));
                        }
                        Role::Query => line_toks.push((t.start, t.end, QUERY, 0)),
                        Role::Filter => line_toks.push((t.start, t.end, FILTER, 0)),
                        Role::Predicate | Role::Not => {
                            line_toks.push((t.start, t.end, PREDICATE, 0))
                        }
                        _ => {}
                    }
                }
            }
        }

        // Templates: everywhere except comments, including bodies and fences.
        if !trimmed.starts_with('#') {
            for (s, e) in template_names(code) {
                let name = &line[s..e];
                if spec::function(name).is_some() {
                    line_toks.push((s, e, FUNCTION, 0));
                } else if captured.contains(name) {
                    line_toks.push((s, e, VARIABLE, CAPTURED));
                } else {
                    line_toks.push((s, e, VARIABLE, 0));
                }
            }
        }

        // A capture name is pushed before its line's templates; keep tokens in order and
        // drop any overlap (a template inside a token already classified).
        line_toks.sort_by_key(|t| (t.0, t.1));
        let mut last_end = 0;
        for (s, e, kind, mods) in line_toks {
            if s >= last_end {
                push(s, e, kind, mods);
                last_end = e;
            }
        }
    }
    out
}

/// LSP's relative encoding.
pub fn encode(toks: &[Tok]) -> Vec<SemanticToken> {
    let mut prev_line = 0;
    let mut prev_start = 0;
    toks.iter()
        .map(|t| {
            let delta_line = t.line - prev_line;
            let delta_start = if delta_line == 0 {
                t.start - prev_start
            } else {
                t.start
            };
            prev_line = t.line;
            prev_start = t.start;
            SemanticToken {
                delta_line,
                delta_start,
                length: t.len,
                token_type: t.kind,
                token_modifiers_bitset: t.mods,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(src: &str) -> Vec<(u32, String, u32, u32)> {
        let lines: Vec<&str> = src.lines().collect();
        tokens(src)
            .into_iter()
            .map(|t| {
                let l = lines[t.line as usize];
                let text: String = String::from_utf16(
                    &l.encode_utf16()
                        .skip(t.start as usize)
                        .take(t.len as usize)
                        .collect::<Vec<_>>(),
                )
                .unwrap();
                (t.line, text, t.kind, t.mods)
            })
            .collect()
    }

    #[test]
    fn query_and_filter_of_the_same_name() {
        let src = "GET https://x\nHTTP 200\n[Asserts]\njsonpath \"$.a\" jsonpath \"$.b\" count == 2\nregex /x/ regex /y/ exists\n";
        let k = kinds(src);
        assert!(k.contains(&(3, "jsonpath".into(), QUERY, 0)));
        assert!(k
            .iter()
            .any(|t| t.0 == 3 && t.1 == "jsonpath" && t.2 == FILTER));
        assert!(k.contains(&(3, "count".into(), FILTER, 0)));
        assert!(k.contains(&(3, "==".into(), PREDICATE, 0)));
        assert!(k.contains(&(4, "regex".into(), QUERY, 0)));
        assert!(k
            .iter()
            .any(|t| t.0 == 4 && t.1 == "regex" && t.2 == FILTER));
        assert!(k.contains(&(4, "exists".into(), PREDICATE, 0)));
    }

    #[test]
    fn captured_variables_are_marked_after_their_capture() {
        let src = "GET {{host}}/a?x={{id}}\nHTTP 200\n[Captures]\nid: jsonpath \"$.id\"\n\nGET {{host}}/b/{{id}}\nX-Id: {{ newUuid }}\n";
        let k = kinds(src);
        assert!(k.contains(&(0, "host".into(), VARIABLE, 0)));
        // Used before its capture: still a configuration variable at that point.
        assert!(k.contains(&(0, "id".into(), VARIABLE, 0)));
        assert!(k.contains(&(3, "id".into(), VARIABLE, DECLARATION)));
        assert!(k.contains(&(3, "jsonpath".into(), QUERY, 0)));
        assert!(k.contains(&(5, "id".into(), VARIABLE, CAPTURED)));
        assert!(k.contains(&(6, "newUuid".into(), FUNCTION, 0)));
    }

    #[test]
    fn comments_fences_and_bodies() {
        let src = "# GET {{nope}}\nPOST https://x # {{nope}}\n```\njsonpath {{in_fence}}\n```\n{\"a\": \"{{json}}\"}\nHTTP 200\n[Asserts]\n# jsonpath \"$\"\nstatus == 200 # count\n";
        let k = kinds(src);
        assert!(!k.iter().any(|t| t.1 == "nope"), "{k:?}");
        assert!(k.contains(&(3, "in_fence".into(), VARIABLE, 0)));
        assert!(!k.iter().any(|t| t.0 == 3 && t.2 == QUERY));
        assert!(k.contains(&(5, "json".into(), VARIABLE, 0)));
        assert!(!k.iter().any(|t| t.0 == 8));
        assert!(k.contains(&(9, "status".into(), QUERY, 0)));
        assert!(!k.iter().any(|t| t.0 == 9 && t.1 == "count"));
    }

    #[test]
    fn utf16_columns_and_order() {
        let src = "GET https://x/é/{{a}}/😀/{{b}}\n";
        let t = tokens(src);
        assert_eq!(t.len(), 2);
        assert_eq!(
            t[0].start,
            "GET https://x/é/{{".encode_utf16().count() as u32
        );
        assert_eq!(
            t[1].start,
            "GET https://x/é/{{a}}/😀/{{".encode_utf16().count() as u32
        );
        let enc = encode(&t);
        assert_eq!(enc[1].delta_line, 0);
        assert_eq!(enc[1].delta_start, t[1].start - t[0].start);
    }

    #[test]
    fn hostile_input_never_panics_and_never_overlaps() {
        let cases = [
            "{{",
            "}}",
            "{{}}",
            "{{ }}",
            "{{{{a}}}}",
            "[Asserts]\n\"",
            "[Asserts]\n`",
            "[Captures]\n:",
            "[Captures]\n: jsonpath",
            "[Asserts]\njsonpath \"$\" ==",
            "```json\n{{a}}",
            "é{{é}}",
            "\u{0}{{a}}",
            "[Asserts]\n{{a}} == {{b}}",
            "[Captures]\nx: {{x}}",
            "GET\n[Asserts]\n# only",
            "[Asserts]\nnot not not",
        ];
        for c in cases {
            let t = tokens(c);
            for w in t.windows(2) {
                assert!(
                    (w[0].line, w[0].start + w[0].len) <= (w[1].line, w[1].start),
                    "{c:?}: {t:?}"
                );
            }
            encode(&t);
        }
    }

    #[test]
    fn random_lines_never_panic() {
        // Deterministic fuzz over the characters that matter to the scanner.
        let alphabet: Vec<&str> = vec![
            "{{",
            "}}",
            "{",
            "}",
            "\"",
            "`",
            "\\",
            "#",
            " ",
            "\t",
            "/",
            ":",
            "[Asserts]",
            "[Captures]",
            "jsonpath",
            "regex",
            "count",
            "==",
            "not",
            "é",
            "😀",
            "\n",
            "```",
            "HTTP 200",
            "GET x",
            "a",
            "-",
            "_",
        ];
        let mut seed: u64 = 0x9E37_79B9_7F4A_7C15;
        for _ in 0..3000 {
            let mut doc = String::new();
            for _ in 0..(seed % 40) {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                doc.push_str(alphabet[(seed >> 33) as usize % alphabet.len()]);
            }
            let t = tokens(&doc);
            for w in t.windows(2) {
                assert!(
                    (w[0].line, w[0].start + w[0].len) <= (w[1].line, w[1].start),
                    "{doc:?}"
                );
            }
            encode(&t);
        }
    }
}
