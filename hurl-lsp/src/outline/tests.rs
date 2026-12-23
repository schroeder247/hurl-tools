use super::*;
use crate::context::{current_request, entry_index_at};

#[test]
fn document_symbol_selection_is_inside_its_range() {
    for src in [
        "GET http://a\n",
        "GET http://a",
        "GET http://a/very/long/url/that/is/longer/than/the/next/line\nHTTP 200\n\nPOST http://b\n",
        "# c\nGET http://a\n\n\n",
        "GET http://a\nHTTP 200\n[Asserts]\njsonpath \"$.GETTER\" exists\nPUT http://b\n{\n}\n",
    ] {
        let syms = document_symbols(src);
        assert!(!syms.is_empty(), "{src:?}");
        for s in &syms {
            let (r, sel) = (s.range, s.selection_range);
            assert!(
                sel.start >= r.start && sel.end <= r.end,
                "{src:?}: {sel:?} not in {r:?}"
            );
        }
    }
    assert_eq!(
        document_symbols(
            "GET http://a\nHTTP 200\n[Asserts]\njsonpath \"$.GETTER\" exists\nPUT http://b\n"
        )
        .len(),
        2
    );
}

#[test]
fn every_method_counts_and_body_lines_do_not() {
    let content = "LOCK {{host}}/f\nHTTP 200\n\nPOST {{host}}/a\n```\nGET http://in-body\n[Asserts]\n```\nHTTP 201\n[Captures]\nid: jsonpath \"$.id\"\n\nPURGE {{host}}/c\n";
    let symbols = document_symbols(content);
    let lines: Vec<u32> = symbols.iter().map(|s| s.range.start.line).collect();
    assert_eq!(lines, [0, 3, 12]);
    assert_eq!(symbols[0].detail.as_deref(), Some("LOCK"));
    let folds = folding_ranges(content);
    let folds: Vec<(u32, u32)> = folds.iter().map(|f| (f.start_line, f.end_line)).collect();
    assert_eq!(folds, [(0, 1), (3, 10), (9, 10), (8, 10)]);
    assert_eq!(entry_index_at(content, 5), Some(2));
    assert_eq!(entry_index_at(content, 12), Some(3));
    let lines: Vec<&str> = content.lines().collect();
    assert_eq!(
        current_request(&lines, 9),
        Some(("POST", "{{host}}/a")),
        "a method line in the body is not the request"
    );
    assert_eq!(current_request(&lines, 1), Some(("LOCK", "{{host}}/f")));
}

#[test]
fn folds_requests_sections_and_responses() {
    let content = "# @name a\nGET {{host}}/a\nAccept: x\nHTTP 200\n[Asserts]\nstatus == 200\njsonpath \"$.a\" == 1\n\n# @name b\nPOST {{host}}/b\n{\n  \"x\": 1\n}\nHTTP 201\n";
    let f: Vec<(u32, u32)> = folding_ranges(content)
        .iter()
        .map(|r| (r.start_line, r.end_line))
        .collect();
    assert!(f.contains(&(1, 6)), "request a: {f:?}");
    assert!(f.contains(&(4, 6)), "[Asserts]: {f:?}");
    assert!(f.contains(&(3, 6)), "response: {f:?}");
    assert!(
        f.contains(&(9, 13)),
        "request b without the next comments: {f:?}"
    );
}
