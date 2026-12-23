use super::json_body::json_body_start_end;
use super::*;
use crate::vocabulary::SNIPPETS;
use hurl_core::parser;

#[test]
fn json_body_snippet_swallows_the_auto_closed_brace() {
    let p = Position {
        line: 3,
        character: 1,
    };
    assert_eq!(json_body_start_end("{}", p).character, 2);
    assert_eq!(json_body_start_end("{ } ", p).character, 4);
    assert_eq!(json_body_start_end("{", p).character, 1);
    assert_eq!(json_body_start_end("{\"a\": 1}", p).character, 1);
}

#[test]
fn accepting_replaces_what_was_typed_and_the_auto_closed_bracket() {
    let apply = |line: &str, col: u32, item: CompletionItem| {
        let mut items = vec![item];
        fix_typed_prefixes(line, Position::new(0, col), &mut items);
        let units: Vec<u16> = line.encode_utf16().collect();
        match &items[0].text_edit {
            Some(CompletionTextEdit::Edit(e)) => format!(
                "{}{}{}",
                String::from_utf16_lossy(&units[..e.range.start.character as usize]),
                e.new_text,
                String::from_utf16_lossy(&units[e.range.end.character as usize..])
            ),
            _ => "word".into(),
        }
    };
    let plain = |label: &str, insert: Option<&str>| CompletionItem {
        label: label.into(),
        insert_text: insert.map(Into::into),
        ..Default::default()
    };
    let edit = |from: u32, to: u32, text: &str| CompletionItem {
        label: text.into(),
        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
            range: Range::new(Position::new(0, from), Position::new(0, to)),
            new_text: text.into(),
        })),
        ..Default::default()
    };
    let header = || plain("Content-Type", Some("Content-Type: "));
    assert_eq!(apply("Content-Ty", 10, header()), "Content-Type: ");
    assert_eq!(apply("content-ty", 10, header()), "Content-Type: ");
    // A plain word, or a fuzzy one, is left to the editor.
    assert_eq!(apply("Cont", 4, header()), "word");
    assert_eq!(apply("cnt", 3, header()), "word");
    assert_eq!(
        apply(
            "Content-Type: application/js",
            28,
            plain("application/json", None)
        ),
        "Content-Type: application/json"
    );
    assert_eq!(apply("[]", 1, edit(0, 1, "[Asserts]")), "[Asserts]");
    assert_eq!(apply("[As]", 3, edit(2, 3, "[Asserts]")), "[Asserts]");
    assert_eq!(apply("[As", 3, edit(2, 3, "[Asserts]")), "[Asserts]");
    assert_eq!(
        apply("  \"na", 5, edit(5, 5, "\"name\": \"${1:Rex}\"")),
        "  \"name\": \"${1:Rex}\""
    );
    assert_eq!(
        apply("  \"na\"", 5, edit(5, 6, "\"name\": \"$1\"")),
        "  \"name\": \"$1\""
    );
    // A JSONPath key inside a quoted query keeps the quotes around it.
    assert_eq!(apply("jsonpath \"$.na\"", 14, plain("name", None)), "word");
}

#[test]
fn every_snippet_expands_to_valid_hurl() {
    /// Expands a snippet body with each placeholder's default text.
    fn expand(s: &str) -> String {
        fn go(c: &[char], i: &mut usize, out: &mut String, stop: Option<char>) {
            while *i < c.len() {
                let ch = c[*i];
                if Some(ch) == stop {
                    *i += 1;
                    return;
                }
                if ch == '\\' && matches!(c.get(*i + 1), Some('$' | '}' | '\\')) {
                    out.push(c[*i + 1]);
                    *i += 2;
                } else if ch == '$' && c.get(*i + 1) == Some(&'{') {
                    *i += 2;
                    while *i < c.len() && c[*i].is_ascii_digit() {
                        *i += 1;
                    }
                    match c.get(*i) {
                        Some(':') => {
                            *i += 1;
                            go(c, i, out, Some('}'));
                        }
                        Some('|') => {
                            *i += 1;
                            let mut first = String::new();
                            while c[*i] != ',' && c[*i] != '|' {
                                first.push(c[*i]);
                                *i += 1;
                            }
                            out.push_str(&first);
                            while c[*i] != '}' {
                                *i += 1;
                            }
                            *i += 1;
                        }
                        _ => *i += 1,
                    }
                } else if ch == '$' && c.get(*i + 1).is_some_and(|d| d.is_ascii_digit()) {
                    *i += 1;
                    while *i < c.len() && c[*i].is_ascii_digit() {
                        *i += 1;
                    }
                } else {
                    out.push(ch);
                    *i += 1;
                }
            }
        }
        let c: Vec<char> = s.chars().collect();
        let mut out = String::new();
        go(&c, &mut 0, &mut out, None);
        out
    }
    let parses = |text: &str| {
        let text = if text.ends_with('\n') {
            text.to_string()
        } else {
            format!("{text}\n")
        };
        [
            text.clone(),
            format!("GET http://x\n{text}"),
            format!("GET http://x\nHTTP 200\n{text}"),
            format!("GET http://x\n{text}HTTP 200\n"),
            format!("POST http://x\n[Multipart]\n{text}"),
        ]
        .iter()
        .any(|t| parser::parse_hurl_file(t).is_ok())
    };
    let mut bodies: Vec<(String, String)> = SNIPPETS
        .iter()
        .map(|(name, _, body, _)| (format!("lsp {name}"), body.to_string()))
        .collect();
    let vscode: serde_json::Value =
        serde_json::from_str(include_str!("../../../editors/vscode/snippets/hurl.json")).unwrap();
    for (name, def) in vscode.as_object().unwrap() {
        let body = match &def["body"] {
            serde_json::Value::Array(lines) => lines
                .iter()
                .map(|l| l.as_str().unwrap())
                .collect::<Vec<_>>()
                .join("\n"),
            serde_json::Value::String(line) => line.clone(),
            _ => continue,
        };
        bodies.push((format!("vscode {name}"), body));
    }
    let broken: Vec<String> = bodies
        .iter()
        .filter(|(_, body)| !parses(&expand(body)))
        .map(|(name, body)| format!("{name}:\n{}", expand(body)))
        .collect();
    assert!(
        broken.is_empty(),
        "snippets that don't parse:\n{}",
        broken.join("\n---\n")
    );
    assert!(bodies.len() >= 80, "found {} snippets", bodies.len());
}

#[test]
fn body_files_list_real_files_nearest_first() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join("fixtures/img")).unwrap();
    std::fs::create_dir_all(root.join(".hurl")).unwrap();
    std::fs::create_dir_all(root.join("node_modules/x")).unwrap();
    for f in [
        "photo.png",
        "a.hurl",
        "fixtures/doc.pdf",
        "fixtures/img/cat.jpg",
        ".hurl/.env",
        "node_modules/x/y.json",
    ] {
        std::fs::write(root.join(f), "x").unwrap();
    }
    assert_eq!(
        body_file_candidates(root),
        vec!["photo.png", "fixtures/doc.pdf", "fixtures/img/cat.jpg"]
    );
}

#[test]
fn accepting_a_variable_writes_one_pair_of_braces() {
    let apply = |line: &str, col: u32| {
        let mut items = vec![CompletionItem {
            label: "{{host}}".into(),
            kind: Some(CompletionItemKind::VARIABLE),
            ..Default::default()
        }];
        fix_variable_edits(line, Position::new(0, col), &mut items);
        let Some(CompletionTextEdit::Edit(e)) = &items[0].text_edit else {
            panic!("no edit")
        };
        let units: Vec<u16> = line.encode_utf16().collect();
        let (s, en) = (
            e.range.start.character as usize,
            e.range.end.character as usize,
        );
        format!(
            "{}{}{}",
            String::from_utf16_lossy(&units[..s]),
            e.new_text,
            String::from_utf16_lossy(&units[en..])
        )
    };
    assert_eq!(apply("POST {{", 7), "POST {{host}}");
    assert_eq!(apply("POST {{}}", 7), "POST {{host}}");
    assert_eq!(apply("POST {{ho", 9), "POST {{host}}");
    assert_eq!(apply("POST {{ho}}/x", 9), "POST {{host}}/x");
    assert_eq!(apply("POST {{ho", 8), "POST {{host}}o");
    assert_eq!(
        apply("Authorization: Bearer ho", 24),
        "Authorization: Bearer {{host}}"
    );
    assert_eq!(apply("GET {{a}}/{{", 12), "GET {{a}}/{{host}}");
    assert_eq!(apply("é {{", 4), "é {{host}}");
    // Picking another variable inside an existing one replaces it whole.
    assert_eq!(apply("GET {{user}}/anything", 10), "GET {{host}}/anything");
    assert_eq!(apply("GET {{user}}/anything", 6), "GET {{host}}/anything");
    assert_eq!(apply("GET {{user}}/anything", 8), "GET {{host}}/anything");
}
