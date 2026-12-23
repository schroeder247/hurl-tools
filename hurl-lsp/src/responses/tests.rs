use super::*;
use serde_json::json;

#[test]
fn jsonpath_prefix_detects_open_paths() {
    assert_eq!(jsonpath_prefix("jsonpath \"$.data."), Some("$.data."));
    assert_eq!(jsonpath_prefix("user: jsonpath \"$.us"), Some("$.us"));
    assert_eq!(jsonpath_prefix("jsonpath \"$.a\" == 1"), None);
    assert_eq!(jsonpath_prefix("header \"x\""), None);
}

#[test]
fn parses_typed_paths() {
    assert_eq!(parse_typed_jsonpath("$."), Some((vec![], String::new())));
    assert_eq!(
        parse_typed_jsonpath("$.data.users[0].na"),
        Some((
            vec![
                PathStep::Key("data".into()),
                PathStep::Key("users".into()),
                PathStep::Index(0)
            ],
            "na".into()
        ))
    );
    assert_eq!(
        parse_typed_jsonpath("$['a b'][*]."),
        Some((
            vec![PathStep::Key("a b".into()), PathStep::Wildcard],
            String::new()
        ))
    );
    assert_eq!(parse_typed_jsonpath("$..x"), None);
}

#[test]
fn completes_keys_under_the_path() {
    let body = json!({"data": {"users": [{"id": 1, "full name": "Ada"}]}});
    let labels = |t: &str| {
        jsonpath_completions(&body, t)
            .into_iter()
            .map(|i| i.label)
            .collect::<Vec<_>>()
    };
    assert_eq!(labels("$."), vec!["data"]);
    assert_eq!(labels("$.data.users"), vec!["users"]);
    assert_eq!(
        labels("$.data.users."),
        Vec::<String>::new()
            .into_iter()
            .chain(["[0]".to_string(), "[*]".to_string()])
            .collect::<Vec<_>>()
    );
    let items = jsonpath_completions(&body, "$.data.users[0].");
    let full = items.iter().find(|i| i.label == "full name").unwrap();
    assert_eq!(full.insert_text.as_deref(), Some("['full name']"));
}

fn make_entry(asserts: Vec<AssertResult>) -> EntryResult {
    EntryResult {
        index: 1,
        line: 1,
        end_line: 10,

        request: "GET https://example.com/posts".to_string(),
        success: asserts.iter().all(|a| a.success),
        status: Some(200),
        time_ms: 217,
        asserts,
        captures: vec![],
        response: None,
        ..Default::default()
    }
}

#[test]
fn assert_section_hover_all_passed() {
    let entry = make_entry(vec![
        AssertResult {
            line: 5,
            success: true,
            message: None,
            ..Default::default()
        },
        AssertResult {
            line: 7,
            success: true,
            message: None,
            ..Default::default()
        },
        AssertResult {
            line: 8,
            success: true,
            message: None,
            ..Default::default()
        },
    ]);
    let file_lines: Vec<&str> = vec![
        "# comment",                   // line 1
        "",                            // line 2
        "GET https://example.com",     // line 3
        "HTTP 200",                    // line 4
        "HTTP 200",                    // line 5
        "[Asserts]",                   // line 6
        "jsonpath \"$\" isCollection", // line 7
        "jsonpath \"$\" count > 0",    // line 8
        "",                            // line 9
    ];

    let result = format_assert_section_hover(&entry, &file_lines, "2026-01-28 00:51:11 UTC");
    assert!(result.is_some());
    let text = result.unwrap();
    assert!(text.contains("**Asserts: 3 passed** ✓"));
    assert!(text.contains("`GET https://example.com/posts`"));
    assert!(text.contains("HTTP 200"));
    assert!(text.contains("217ms"));
    assert!(text.contains("- ✓ `HTTP 200`"));
    assert!(text.contains("- ✓ `jsonpath \"$\" isCollection`"));
    assert!(text.contains("- ✓ `jsonpath \"$\" count > 0`"));
    assert!(text.contains("_Last run: 2026-01-28 00:51:11 UTC_"));
    // Should NOT contain failure marker
    assert!(!text.contains("✗"));
}

#[test]
fn assert_section_hover_with_failure() {
    let entry = make_entry(vec![
        AssertResult {
            line: 5,
            success: true,
            message: None,
            ..Default::default()
        },
        AssertResult {
            line: 7,
            success: true,
            message: None,
            ..Default::default()
        },
        AssertResult {
            line: 8,
            success: false,
            message: Some("actual value is 0".to_string()),
            ..Default::default()
        },
    ]);
    let file_lines: Vec<&str> = vec![
        "",
        "",
        "",
        "",
        "HTTP 200",
        "[Asserts]",
        "jsonpath \"$\" isCollection",
        "jsonpath \"$\" count > 0",
        "",
    ];

    let result = format_assert_section_hover(&entry, &file_lines, "2026-01-28 00:51:11 UTC");
    let text = result.unwrap();
    assert!(text.contains("**Asserts: 2 passed, 1 failed** ✗"));
    assert!(text.contains("- ✗ `jsonpath \"$\" count > 0` — actual value is 0"));
}

#[test]
fn assert_section_hover_empty_asserts() {
    let entry = make_entry(vec![]);
    let result = format_assert_section_hover(&entry, &[], "2026-01-28");
    assert!(result.is_none());
}

#[test]
fn assert_line_hover_passed() {
    let entry = make_entry(vec![AssertResult {
        line: 7,
        success: true,
        message: None,
        ..Default::default()
    }]);
    let result = format_assert_line_hover(&entry, 7);
    let text = result.unwrap();
    assert!(text.contains("**Assertion passed** ✓"));
    assert!(text.contains("`GET https://example.com/posts`"));
    assert!(text.contains("HTTP 200"));
    assert!(text.contains("217ms"));
}

#[test]
fn assert_line_hover_failed() {
    let entry = make_entry(vec![AssertResult {
        line: 8,
        success: false,
        message: Some("actual value is 0".to_string()),
        ..Default::default()
    }]);
    let result = format_assert_line_hover(&entry, 8);
    let text = result.unwrap();
    assert!(text.contains("**Assertion failed** ✗"));
    assert!(text.contains("actual value is 0"));
    assert!(text.contains("`GET https://example.com/posts`"));
}

#[test]
fn assert_line_hover_no_match() {
    let entry = make_entry(vec![AssertResult {
        line: 7,
        success: true,
        message: None,
        ..Default::default()
    }]);
    let result = format_assert_line_hover(&entry, 99);
    assert!(result.is_none());
}

#[test]
fn assert_line_hover_multiple_asserts_same_line() {
    let entry = make_entry(vec![
        AssertResult {
            line: 5,
            success: true,
            message: None,
            ..Default::default()
        },
        AssertResult {
            line: 5,
            success: false,
            message: Some("wrong status".to_string()),
            ..Default::default()
        },
    ]);
    let result = format_assert_line_hover(&entry, 5);
    let text = result.unwrap();
    assert!(text.contains("**Assertion passed** ✓"));
    assert!(text.contains("---"));
    assert!(text.contains("**Assertion failed** ✗"));
    assert!(text.contains("wrong status"));
}
