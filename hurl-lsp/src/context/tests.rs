use super::*;
use crate::context::CompletionContext;

#[test]
fn a_blank_line_under_asserts_completes_queries() {
    for (src, line) in [
        ("GET http://a\nHTTP 200\n[Asserts]\n", 3),
        ("GET http://a\nHTTP 200\n[Asserts]\n\n", 3),
        ("GET http://a\nHTTP 200\n[Asserts]\nstatus == 200\n", 4),
    ] {
        assert!(
            matches!(
                get_completion_context(src, Position::new(line, 0)),
                CompletionContext::InAsserts
            ),
            "{src:?} line {line}"
        );
    }
    assert!(matches!(
        get_completion_context("GET http://a\nHTTP 200\n[Captures]\n", Position::new(3, 0)),
        CompletionContext::InCaptures
    ));
}

#[test]
fn ctx_empty_file() {
    assert!(matches!(
        get_completion_context(
            "",
            Position {
                line: 0,
                character: 0
            }
        ),
        CompletionContext::LineStart
    ));
}

#[test]
fn ctx_line_start_between_entries() {
    let content = "GET https://api.com\nHTTP 200\n\n";
    assert!(matches!(
        get_completion_context(
            content,
            Position {
                line: 2,
                character: 0
            }
        ),
        CompletionContext::LineStart
    ));
}

#[test]
fn ctx_method_url_get() {
    assert!(matches!(
        get_completion_context(
            "GET ",
            Position {
                line: 0,
                character: 4
            }
        ),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn ctx_method_url_post() {
    assert!(matches!(
        get_completion_context(
            "POST ",
            Position {
                line: 0,
                character: 5
            }
        ),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn ctx_http_version() {
    assert!(matches!(
        get_completion_context(
            "HTTP",
            Position {
                line: 0,
                character: 4
            }
        ),
        CompletionContext::HttpVersion
    ));
}

#[test]
fn ctx_http_status() {
    assert!(matches!(
        get_completion_context(
            "HTTP 2",
            Position {
                line: 0,
                character: 6
            }
        ),
        CompletionContext::HttpStatus
    ));
}

#[test]
fn ctx_after_request() {
    let content = "GET {{host}}/api\n";
    assert!(matches!(
        get_completion_context(
            content,
            Position {
                line: 1,
                character: 0
            }
        ),
        CompletionContext::AfterRequest
    ));
}

#[test]
fn ctx_section_bracket() {
    let content = "GET url\n[";
    assert!(matches!(
        get_completion_context(
            content,
            Position {
                line: 1,
                character: 1
            }
        ),
        CompletionContext::Section
    ));
}

#[test]
fn ctx_in_asserts() {
    let content = "GET url\nHTTP 200\n[Asserts]\n";
    assert!(matches!(
        get_completion_context(
            content,
            Position {
                line: 3,
                character: 0
            }
        ),
        CompletionContext::InAsserts
    ));
}

#[test]
fn ctx_in_captures() {
    let content = "GET url\nHTTP 200\n[Captures]\n";
    assert!(matches!(
        get_completion_context(
            content,
            Position {
                line: 3,
                character: 0
            }
        ),
        CompletionContext::InCaptures
    ));
}

#[test]
fn ctx_in_options() {
    let content = "GET url\n[Options]\n";
    assert!(matches!(
        get_completion_context(
            content,
            Position {
                line: 2,
                character: 0
            }
        ),
        CompletionContext::InOptions
    ));
}

#[test]
fn ctx_after_query() {
    let content = "GET url\nHTTP 200\n[Asserts]\nstatus ==";
    assert!(matches!(
        get_completion_context(
            content,
            Position {
                line: 3,
                character: 9
            }
        ),
        CompletionContext::AfterQuery
    ));
}

#[test]
fn ctx_json_body_start() {
    let content = "POST url\n{";
    assert!(matches!(
        get_completion_context(
            content,
            Position {
                line: 1,
                character: 1
            }
        ),
        CompletionContext::JsonBodyStart
    ));
}

#[test]
fn ctx_json_body_inside() {
    // Inside an existing JSON body, non-empty line triggers JsonBody
    let content = "POST url\n{\n  \"";
    assert!(matches!(
        get_completion_context(
            content,
            Position {
                line: 2,
                character: 3
            }
        ),
        CompletionContext::JsonBody
    ));
}

#[test]
fn ctx_variable_double_brace() {
    // Double brace NOT at line start (after "GET ")
    let content = "GET {{";
    assert!(matches!(
        get_completion_context(
            content,
            Position {
                line: 0,
                character: 6
            }
        ),
        CompletionContext::VariableAfterDoubleBrace | CompletionContext::MethodUrl
    ));
}

#[test]
fn ctx_variable_double_brace_in_header() {
    let content = "GET url\nAuthorization: Bearer {{";
    assert!(matches!(
        get_completion_context(
            content,
            Position {
                line: 1,
                character: 30
            }
        ),
        CompletionContext::VariableAfterDoubleBrace
    ));
}

#[test]
fn ctx_half_typed_variable() {
    for line in [
        "Authorization: Bearer {{to",
        "Accept: {{to",
        "GET {{ho",
        "GET {{host}}/x/{{i",
        "X-Id: {{ na",
    ] {
        let content = format!("GET url\n{line}}}}}");
        let at = Position::new(1, line.len() as u32);
        assert!(
            matches!(
                get_completion_context(&content, at),
                CompletionContext::VariableAfterDoubleBrace
            ),
            "{line}"
        );
    }
    assert_eq!(open_variable("GET {{host}}/x"), None);
    assert_eq!(open_variable("X: {{getEnv \"A"), None);
}

#[test]
fn ctx_content_type_value() {
    let content = "GET url\nContent-Type: ";
    assert!(matches!(
        get_completion_context(
            content,
            Position {
                line: 1,
                character: 14
            }
        ),
        CompletionContext::ContentTypeValue
    ));
}

#[test]
fn ctx_authorization_value() {
    let content = "GET url\nAuthorization: ";
    assert!(matches!(
        get_completion_context(
            content,
            Position {
                line: 1,
                character: 15
            }
        ),
        CompletionContext::AuthorizationValue
    ));
}

#[test]
fn ctx_cache_control_value() {
    let content = "GET url\nCache-Control: ";
    assert!(matches!(
        get_completion_context(
            content,
            Position {
                line: 1,
                character: 15
            }
        ),
        CompletionContext::CacheControlValue
    ));
}

#[test]
fn ctx_file_body() {
    let content = "POST url\nfile,";
    assert!(matches!(
        get_completion_context(
            content,
            Position {
                line: 1,
                character: 5
            }
        ),
        CompletionContext::FileBody
    ));
}

#[test]
fn ctx_xml_body_start() {
    let content = "POST url\n<";
    assert!(matches!(
        get_completion_context(
            content,
            Position {
                line: 1,
                character: 1
            }
        ),
        CompletionContext::XmlBodyStart
    ));
}

#[test]
fn ctx_in_query_params() {
    let content = "GET url\n[Query]\n";
    assert!(matches!(
        get_completion_context(
            content,
            Position {
                line: 2,
                character: 0
            }
        ),
        CompletionContext::InQueryParams
    ));
}

#[test]
fn ctx_in_form_params() {
    let content = "GET url\n[Form]\n";
    assert!(matches!(
        get_completion_context(
            content,
            Position {
                line: 2,
                character: 0
            }
        ),
        CompletionContext::InFormParams
    ));
}

#[test]
fn ctx_in_basic_auth() {
    let content = "GET url\n[BasicAuth]\n";
    assert!(matches!(
        get_completion_context(
            content,
            Position {
                line: 2,
                character: 0
            }
        ),
        CompletionContext::InBasicAuth
    ));
}

#[test]
fn ctx_in_headers() {
    let content = "GET url\nX-Custom";
    assert!(matches!(
        get_completion_context(
            content,
            Position {
                line: 1,
                character: 8
            }
        ),
        CompletionContext::InHeaders
    ));
}

#[test]
fn doc_ctx_empty() {
    assert!(matches!(
        get_document_context(&[], 0),
        DocumentContext::BetweenEntries
    ));
}

#[test]
fn doc_ctx_after_request() {
    let lines = vec!["GET url", ""];
    assert!(matches!(
        get_document_context(&lines, 1),
        DocumentContext::AfterRequestLine
    ));
}

#[test]
fn doc_ctx_after_response() {
    // Empty line after HTTP response with no section -> BetweenEntries
    // (empty line causes crossed_empty_line=true, triggering new block)
    let lines = vec!["GET url", "HTTP 200", ""];
    assert!(matches!(
        get_document_context(&lines, 2),
        DocumentContext::BetweenEntries
    ));
}

#[test]
fn doc_ctx_after_response_no_blank() {
    // Non-empty line immediately after HTTP response -> AfterResponseLine
    let lines = vec!["GET url", "HTTP 200", "[Asserts]"];
    assert!(matches!(
        get_document_context(&lines, 1),
        DocumentContext::AfterResponseLine
    ));
}

#[test]
fn doc_ctx_in_asserts() {
    // Non-empty line inside [Asserts] section (no blank line crossing)
    let lines = vec!["GET url", "HTTP 200", "[Asserts]", "status == 200"];
    assert!(matches!(
        get_document_context(&lines, 3),
        DocumentContext::InSection(ref s) if s == "[Asserts]"
    ));
}

#[test]
fn doc_ctx_in_captures() {
    // Non-empty line inside [Captures] section (no blank line crossing)
    let lines = vec!["GET url", "HTTP 200", "[Captures]", "token: jsonpath"];
    assert!(matches!(
        get_document_context(&lines, 3),
        DocumentContext::InSection(ref s) if s == "[Captures]"
    ));
}

#[test]
fn doc_ctx_between_entries() {
    let lines = vec!["GET url", "HTTP 200", "", ""];
    assert!(matches!(
        get_document_context(&lines, 3),
        DocumentContext::BetweenEntries
    ));
}

#[test]
fn doc_ctx_in_options() {
    let lines = vec!["GET url", "[Options]", ""];
    assert!(matches!(
        get_document_context(&lines, 2),
        DocumentContext::InSection(ref s) if s == "[Options]"
    ));
}

#[test]
fn doc_ctx_after_headers() {
    let lines = vec!["GET url", "Content-Type: json", ""];
    assert!(matches!(
        get_document_context(&lines, 2),
        DocumentContext::AfterRequestLine
    ));
}

#[test]
fn doc_ctx_multiple_entries() {
    // Empty line after second response -> BetweenEntries (crossed empty line)
    let lines = vec!["GET url1", "HTTP 200", "", "GET url2", "HTTP 201", ""];
    assert!(matches!(
        get_document_context(&lines, 5),
        DocumentContext::BetweenEntries
    ));
}

#[test]
fn doc_ctx_multiple_entries_no_blank() {
    // Non-empty content right after second HTTP response -> AfterResponseLine
    let lines = vec![
        "GET url1",
        "HTTP 200",
        "",
        "GET url2",
        "HTTP 201",
        "[Asserts]",
    ];
    assert!(matches!(
        get_document_context(&lines, 4),
        DocumentContext::AfterResponseLine
    ));
}

#[test]
fn doc_ctx_in_query() {
    let lines = vec!["GET url", "[Query]", ""];
    assert!(matches!(
        get_document_context(&lines, 2),
        DocumentContext::InSection(ref s) if s == "[Query]"
    ));
}

#[test]
fn body_not_started_after_method() {
    let lines = vec!["GET url", ""];
    assert_eq!(has_body_started(&lines, 1), (false, None));
}

#[test]
fn body_started_json() {
    let lines = vec!["POST url", "{", ""];
    assert_eq!(has_body_started(&lines, 2), (true, Some("json")));
}

#[test]
fn body_started_xml() {
    let lines = vec!["POST url", "<root>", ""];
    assert_eq!(has_body_started(&lines, 2), (true, Some("xml")));
}

#[test]
fn body_started_file() {
    let lines = vec!["POST url", "file,path;", ""];
    assert_eq!(has_body_started(&lines, 2), (true, Some("file")));
}

#[test]
fn body_not_started_header_only() {
    let lines = vec!["POST url", "Content-Type: json", ""];
    assert_eq!(has_body_started(&lines, 2), (false, None));
}

#[test]
fn body_not_started_after_response() {
    let lines = vec!["POST url", "HTTP 200", ""];
    assert_eq!(has_body_started(&lines, 2), (false, None));
}

#[test]
fn body_started_raw_string() {
    let lines = vec!["POST url", "```", ""];
    assert_eq!(has_body_started(&lines, 2), (true, Some("raw")));
}

#[test]
fn body_not_started_with_section() {
    let lines = vec!["POST url", "[Options]", "verbose: true", ""];
    assert_eq!(has_body_started(&lines, 3), (false, None));
}

#[test]
fn json_body_inside_braces() {
    let lines = vec!["POST url", "{", "  \"name\": \"val\"", ""];
    assert!(is_in_json_body(&lines, 3));
}

#[test]
fn json_body_after_close() {
    let lines = vec!["POST url", "{", "}", ""];
    assert!(!is_in_json_body(&lines, 3));
}

#[test]
fn json_body_nested_object() {
    let lines = vec!["POST url", "{", "  \"obj\": {", ""];
    assert!(is_in_json_body(&lines, 3));
}

#[test]
fn json_body_before_body() {
    let lines = vec!["POST url", ""];
    assert!(!is_in_json_body(&lines, 1));
}

#[test]
fn json_body_skip_variables() {
    let lines = vec!["POST url", "{", "  \"x\": \"{{var}}\"", ""];
    assert!(is_in_json_body(&lines, 3));
}

#[test]
fn json_body_skip_strings() {
    let lines = vec!["POST url", "{", "  \"x\": \"}\"", ""];
    assert!(is_in_json_body(&lines, 3));
}

#[test]
fn json_keys_empty_body() {
    let lines = vec!["{", ""];
    assert!(find_defined_json_keys(&lines, 1).is_empty());
}

#[test]
fn json_keys_single() {
    let lines = vec!["{", "  \"name\": \"val\",", ""];
    assert_eq!(find_defined_json_keys(&lines, 2), vec!["name"]);
}

#[test]
fn json_keys_multiple() {
    let lines = vec!["{", "  \"a\": 1,", "  \"b\": 2,", ""];
    let keys = find_defined_json_keys(&lines, 3);
    assert!(keys.contains(&"a".to_string()));
    assert!(keys.contains(&"b".to_string()));
}

#[test]
fn json_keys_nested_excluded() {
    let lines = vec!["{", "  \"outer\": {", "    \"inner\": 1", "  },", ""];
    let keys = find_defined_json_keys(&lines, 4);
    assert!(keys.contains(&"outer".to_string()));
    assert!(!keys.contains(&"inner".to_string()));
}

#[test]
fn json_keys_past_close() {
    let lines = vec!["{", "  \"a\": 1", "}", ""];
    assert!(find_defined_json_keys(&lines, 3).is_empty());
}

#[test]
fn url_detect_simple() {
    let lines = vec!["GET https://api.com/users", ""];
    assert_eq!(
        find_current_entry_url(&lines, 1),
        Some("https://api.com/users".to_string())
    );
}

#[test]
fn url_detect_with_headers() {
    let lines = vec!["POST {{host}}/api", "Content-Type: json", ""];
    assert_eq!(
        find_current_entry_url(&lines, 2),
        Some("{{host}}/api".to_string())
    );
}

#[test]
fn url_detect_none_at_start() {
    let lines = vec!["# comment", ""];
    assert_eq!(find_current_entry_url(&lines, 1), None);
}

#[test]
fn url_detect_skips_response() {
    let lines = vec!["GET url1", "HTTP 200", "GET url2", ""];
    assert_eq!(find_current_entry_url(&lines, 3), Some("url2".to_string()));
}

#[test]
fn keys_written_after_the_cursor_and_arrays_count_as_defined() {
    let lines = vec![
        "POST http://x/pet",
        "{",
        "  \"name\": \"rex\",",
        "  ",
        "  \"photoUrls\": [",
        "    \"a\"",
        "  ],",
        "  \"category\": {\"id\": 1},",
        "  \"tags\": [{\"name\": \"x\"}]",
        "}",
        "HTTP 200",
    ];
    let mut keys = find_defined_json_keys(&lines, 3);
    keys.sort();
    assert_eq!(keys, vec!["category", "name", "photoUrls", "tags"]);
}

pub(crate) fn pos(line: u32, character: u32) -> Position {
    Position { line, character }
}

// -- Empty/Minimal Files --

#[test]
fn pass5_completely_empty() {
    assert!(matches!(
        get_completion_context("", pos(0, 0)),
        CompletionContext::LineStart
    ));
}

#[test]
fn pass5_single_newline() {
    assert!(matches!(
        get_completion_context("\n", pos(1, 0)),
        CompletionContext::LineStart
    ));
}

#[test]
fn pass5_only_whitespace() {
    assert!(matches!(
        get_completion_context("   ", pos(0, 3)),
        CompletionContext::LineStart
    ));
}

#[test]
fn pass5_only_comment() {
    assert!(matches!(
        get_completion_context("# just a comment", pos(0, 17)),
        CompletionContext::General
    ));
}

#[test]
fn pass5_multiple_comments() {
    assert!(matches!(
        get_completion_context("# one\n# two\n# three\n", pos(3, 0)),
        CompletionContext::LineStart
    ));
}

// -- Incomplete Entries --

#[test]
fn pass5_method_no_url() {
    assert!(matches!(
        get_completion_context("GET", pos(0, 3)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass5_method_lowercase() {
    assert!(matches!(
        get_completion_context("get ", pos(0, 4)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass5_partial_method() {
    assert!(matches!(
        get_completion_context("GE", pos(0, 2)),
        CompletionContext::LineStart
    ));
}

#[test]
fn pass5_partial_del() {
    assert!(matches!(
        get_completion_context("DE", pos(0, 2)),
        CompletionContext::LineStart
    ));
}

#[test]
fn pass5_http_only() {
    assert!(matches!(
        get_completion_context("HTTP", pos(0, 4)),
        CompletionContext::HttpVersion
    ));
}

#[test]
fn pass5_http_slash() {
    assert!(matches!(
        get_completion_context("HTTP/", pos(0, 5)),
        CompletionContext::HttpVersion
    ));
}

#[test]
fn pass5_http_space_no_status() {
    assert!(matches!(
        get_completion_context("HTTP ", pos(0, 5)),
        CompletionContext::HttpStatus
    ));
}

#[test]
fn pass5_incomplete_url() {
    assert!(matches!(
        get_completion_context("POST https://ex", pos(0, 15)),
        CompletionContext::MethodUrl
    ));
}

// -- Malformed JSON Bodies --

#[test]
fn pass5_unclosed_brace() {
    let content = "POST url\n{\n  \"key\": 1\n";
    assert!(matches!(
        get_completion_context(content, pos(3, 0)),
        CompletionContext::JsonBody
    ));
}

#[test]
fn pass5_nested_open() {
    let content = "POST url\n{\n  \"obj\": {\n";
    assert!(matches!(
        get_completion_context(content, pos(3, 0)),
        CompletionContext::JsonBody
    ));
}

#[test]
fn pass5_nested_close_outer_open() {
    let content = "POST url\n{\n  \"obj\": {\n  },\n";
    assert!(matches!(
        get_completion_context(content, pos(4, 0)),
        CompletionContext::JsonBody
    ));
}

#[test]
fn pass5_array_in_body() {
    let content = "POST url\n{\n  \"arr\": [\n";
    assert!(matches!(
        get_completion_context(content, pos(3, 0)),
        CompletionContext::General
    ));
}

#[test]
fn pass5_string_with_brace() {
    let content = "POST url\n{\n  \"x\": \"}\"\n";
    assert!(matches!(
        get_completion_context(content, pos(3, 0)),
        CompletionContext::JsonBody
    ));
}

#[test]
fn pass5_variable_in_body() {
    let content = "POST url\n{\n  \"x\": \"{{var}}\"\n";
    assert!(matches!(
        get_completion_context(content, pos(3, 0)),
        CompletionContext::JsonBody
    ));
}

#[test]
fn pass5_empty_json_body() {
    let content = "POST url\n{\n";
    assert!(matches!(
        get_completion_context(content, pos(2, 0)),
        CompletionContext::JsonBody
    ));
}

#[test]
fn pass5_json_then_get() {
    let content = "POST url\n{\n}\nGET ";
    assert!(matches!(
        get_completion_context(content, pos(3, 4)),
        CompletionContext::MethodUrl
    ));
}

// -- Body Detection Edge Cases --

#[test]
fn pass5_get_with_body() {
    let content = "GET url\n{";
    assert!(matches!(
        get_completion_context(content, pos(1, 1)),
        CompletionContext::JsonBodyStart
    ));
}

#[test]
fn pass5_no_body_header_only() {
    let content = "POST url\nContent-Type: json\n";
    assert!(matches!(
        get_completion_context(content, pos(2, 0)),
        CompletionContext::AfterRequest
    ));
}

#[test]
fn pass5_second_brace_after_close() {
    // body_started=true and body_type=Some("json") → JsonBody via fallback at line 1430
    let content = "POST url\n{\n}\n{";
    assert!(matches!(
        get_completion_context(content, pos(3, 1)),
        CompletionContext::JsonBody
    ));
}

#[test]
fn pass5_xml_body_start() {
    let content = "POST url\n<";
    assert!(matches!(
        get_completion_context(content, pos(1, 1)),
        CompletionContext::XmlBodyStart
    ));
}

#[test]
fn pass5_raw_string_body() {
    let content = "POST url\n`";
    assert!(matches!(
        get_completion_context(content, pos(1, 1)),
        CompletionContext::RawStringBody
    ));
}

#[test]
fn pass5_file_body() {
    let content = "POST url\nfile,";
    assert!(matches!(
        get_completion_context(content, pos(1, 5)),
        CompletionContext::FileBody
    ));
}

#[test]
fn pass5_base64_body() {
    let content = "POST url\nbase64,";
    assert!(matches!(
        get_completion_context(content, pos(1, 7)),
        CompletionContext::InlineBytes
    ));
}

#[test]
fn pass5_hex_body() {
    let content = "POST url\nhex,";
    assert!(matches!(
        get_completion_context(content, pos(1, 4)),
        CompletionContext::InlineBytes
    ));
}

#[test]
fn pass5_brace_after_options_section() {
    // { after [Options] section: InSection context → JsonBody via is_in_json_body fallback
    let content = "POST url\n[Options]\nverbose: true\n{";
    assert!(matches!(
        get_completion_context(content, pos(3, 1)),
        CompletionContext::JsonBody
    ));
}

#[test]
fn pass5_double_brace_line_start_after_req() {
    // {{ at line start: suppressed, falls to General (no completions)
    let content = "POST url\n{{";
    assert!(matches!(
        get_completion_context(content, pos(1, 2)),
        CompletionContext::General
    ));
}

#[test]
fn pass5_has_body_json() {
    let lines = vec!["POST url", "{", "  \"key\": 1", ""];
    assert_eq!(has_body_started(&lines, 3), (true, Some("json")));
}

// -- Multi-Entry Tests --

#[test]
fn pass5_second_entry() {
    let content = "GET url\nHTTP 200\n\nPOST ";
    assert!(matches!(
        get_completion_context(content, pos(3, 5)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass5_after_asserts_blank() {
    let content = "GET url\nHTTP 200\n[Asserts]\nstatus == 200\n\n";
    assert!(matches!(
        get_completion_context(content, pos(4, 0)),
        CompletionContext::LineStart
    ));
}

#[test]
fn pass5_response_after_request() {
    let content = "GET url\nHTTP";
    assert!(matches!(
        get_completion_context(content, pos(1, 4)),
        CompletionContext::HttpVersion
    ));
}

#[test]
fn pass5_three_entries() {
    let content = "GET a\nHTTP 200\n\nPOST b\nHTTP 201\n\nDELETE ";
    assert!(matches!(
        get_completion_context(content, pos(6, 7)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass5_url_isolation_entry1() {
    let lines = vec!["GET url1", "{", "", ""];
    assert_eq!(find_current_entry_url(&lines, 1), Some("url1".to_string()));
}

#[test]
fn pass5_url_isolation_entry2() {
    let lines = vec!["GET url1", "HTTP 200", "", "POST url2", "{", ""];
    assert_eq!(find_current_entry_url(&lines, 4), Some("url2".to_string()));
}

#[test]
fn pass5_url_isolation_entry3() {
    let lines = vec![
        "GET url1",
        "HTTP 200",
        "",
        "POST url2",
        "HTTP 201",
        "",
        "DELETE url3",
        "",
    ];
    assert_eq!(find_current_entry_url(&lines, 7), Some("url3".to_string()));
}

// -- Variable Edge Cases --

#[test]
fn pass5_brace_in_header() {
    let content = "GET url\nAuth: {";
    assert!(matches!(
        get_completion_context(content, pos(1, 7)),
        CompletionContext::VariableAfterSingleBrace
    ));
}

#[test]
fn pass5_double_brace_in_header() {
    let content = "GET url\nAuth: {{";
    assert!(matches!(
        get_completion_context(content, pos(1, 8)),
        CompletionContext::VariableAfterDoubleBrace
    ));
}

#[test]
fn pass5_brace_mid_url() {
    // Method check fires before variable check → MethodUrl
    let content = "GET {{host}}/api/{{";
    assert!(matches!(
        get_completion_context(content, pos(0, 19)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass5_brace_at_url_start() {
    // Method check fires before variable check → MethodUrl
    let content = "GET {{";
    assert!(matches!(
        get_completion_context(content, pos(0, 6)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass5_brace_line_start_standalone() {
    // {{ at very start: suppressed, falls to General (no completions)
    let content = "{{";
    assert!(matches!(
        get_completion_context(content, pos(0, 2)),
        CompletionContext::General
    ));
}

// -- JSON Key & Body Helper Tests --

#[test]
fn pass5_keys_empty_body() {
    let lines = vec!["{", ""];
    assert!(find_defined_json_keys(&lines, 1).is_empty());
}

#[test]
fn pass5_keys_nested_excluded() {
    let lines = vec!["{", "  \"outer\": {", "    \"inner\": 1", "  },", ""];
    let keys = find_defined_json_keys(&lines, 4);
    assert!(keys.contains(&"outer".to_string()));
    assert!(!keys.contains(&"inner".to_string()));
}

#[test]
fn pass5_keys_after_close() {
    let lines = vec!["{", "  \"a\": 1", "}", ""];
    assert!(find_defined_json_keys(&lines, 3).is_empty());
}

#[test]
fn pass5_keys_with_variable() {
    let lines = vec!["{", "  \"id\": {{var}}", ""];
    let keys = find_defined_json_keys(&lines, 2);
    assert!(keys.contains(&"id".to_string()));
}

#[test]
fn pass5_json_body_multiple_entries() {
    // Second entry's body independent of first
    let lines = vec!["POST url1", "{", "}", "", "POST url2", "{", ""];
    assert!(is_in_json_body(&lines, 6));
}

#[test]
fn pass5_json_body_escaped_quote() {
    // String with \" → tracking correct
    let lines = vec!["POST url", "{", "  \"x\": \"a\\\"b\"", ""];
    assert!(is_in_json_body(&lines, 3));
}

// -- Header Value Context Tests --

#[test]
fn pass4_content_type() {
    let content = "POST url\nContent-Type: ";
    assert!(matches!(
        get_completion_context(content, pos(1, 14)),
        CompletionContext::ContentTypeValue
    ));
}

#[test]
fn pass4_accept() {
    let content = "GET url\nAccept: ";
    assert!(matches!(
        get_completion_context(content, pos(1, 8)),
        CompletionContext::ContentTypeValue
    ));
}

#[test]
fn pass4_accept_encoding() {
    let content = "GET url\nAccept-Encoding: ";
    assert!(matches!(
        get_completion_context(content, pos(1, 17)),
        CompletionContext::AcceptEncodingValue
    ));
}

#[test]
fn pass4_cache_control() {
    let content = "GET url\nCache-Control: ";
    assert!(matches!(
        get_completion_context(content, pos(1, 15)),
        CompletionContext::CacheControlValue
    ));
}

#[test]
fn pass4_authorization() {
    let content = "GET url\nAuthorization: ";
    assert!(matches!(
        get_completion_context(content, pos(1, 15)),
        CompletionContext::AuthorizationValue
    ));
}

#[test]
fn pass4_connection() {
    let content = "GET url\nConnection: ";
    assert!(matches!(
        get_completion_context(content, pos(1, 12)),
        CompletionContext::ConnectionValue
    ));
}

#[test]
fn pass4_accept_language() {
    let content = "GET url\nAccept-Language: ";
    assert!(matches!(
        get_completion_context(content, pos(1, 17)),
        CompletionContext::AcceptLanguageValue
    ));
}

#[test]
fn pass4_content_disposition() {
    let content = "GET url\nContent-Disposition: ";
    assert!(matches!(
        get_completion_context(content, pos(1, 21)),
        CompletionContext::ContentDispositionValue
    ));
}

#[test]
fn pass4_unknown_header() {
    let content = "GET url\nX-Custom: ";
    assert!(matches!(
        get_completion_context(content, pos(1, 10)),
        CompletionContext::General
    ));
}

#[test]
fn pass4_content_encoding() {
    let content = "GET url\nContent-Encoding: ";
    assert!(matches!(
        get_completion_context(content, pos(1, 18)),
        CompletionContext::AcceptEncodingValue
    ));
}

#[test]
fn pass4_auth_with_bearer_var() {
    let content = "GET url\nAuthorization: Bearer {{";
    assert!(matches!(
        get_completion_context(content, pos(1, 30)),
        CompletionContext::VariableAfterDoubleBrace
    ));
}

#[test]
fn pass4_accept_typing_value() {
    let content = "GET url\nAccept: application/";
    assert!(matches!(
        get_completion_context(content, pos(1, 20)),
        CompletionContext::ContentTypeValue
    ));
}

// -- Section Context Tests --

#[test]
fn pass4_query_section() {
    let content = "GET url\n[Query]\n";
    assert!(matches!(
        get_completion_context(content, pos(2, 0)),
        CompletionContext::InQueryParams
    ));
}

#[test]
fn pass4_query_string_params() {
    let content = "GET url\n[QueryStringParams]\n";
    assert!(matches!(
        get_completion_context(content, pos(2, 0)),
        CompletionContext::InQueryParams
    ));
}

#[test]
fn pass4_form_section() {
    let content = "POST url\n[Form]\n";
    assert!(matches!(
        get_completion_context(content, pos(2, 0)),
        CompletionContext::InFormParams
    ));
}

#[test]
fn pass4_form_params() {
    let content = "POST url\n[FormParams]\n";
    assert!(matches!(
        get_completion_context(content, pos(2, 0)),
        CompletionContext::InFormParams
    ));
}

#[test]
fn pass4_multipart_section() {
    let content = "POST url\n[Multipart]\n";
    assert!(matches!(
        get_completion_context(content, pos(2, 0)),
        CompletionContext::InMultipart
    ));
}

#[test]
fn pass4_multipart_data() {
    let content = "POST url\n[MultipartFormData]\n";
    assert!(matches!(
        get_completion_context(content, pos(2, 0)),
        CompletionContext::InMultipart
    ));
}

#[test]
fn pass4_basicauth_section() {
    let content = "GET url\n[BasicAuth]\n";
    assert!(matches!(
        get_completion_context(content, pos(2, 0)),
        CompletionContext::InBasicAuth
    ));
}

#[test]
fn pass4_cookies_section() {
    let content = "GET url\n[Cookies]\n";
    assert!(matches!(
        get_completion_context(content, pos(2, 0)),
        CompletionContext::InCookies
    ));
}

#[test]
fn pass4_options_section() {
    let content = "GET url\n[Options]\n";
    assert!(matches!(
        get_completion_context(content, pos(2, 0)),
        CompletionContext::InOptions
    ));
}

#[test]
fn a_partly_typed_section_name_is_still_a_section() {
    for (content, col) in [
        ("GET url\n[Qu]", 3),
        ("GET url\n[Qu", 3),
        ("GET url\nHTTP 200\n[As]", 3),
    ] {
        let line = content.lines().count() as u32 - 1;
        assert!(
            matches!(
                get_completion_context(content, pos(line, col)),
                CompletionContext::Section
            ),
            "{content:?}"
        );
    }
}

#[test]
fn pass4_section_bracket_alone() {
    let content = "POST url\n[";
    assert!(matches!(
        get_completion_context(content, pos(1, 1)),
        CompletionContext::Section
    ));
}

#[test]
fn pass4_section_bracket_after_header() {
    let content = "POST url\nheader: val\n[";
    assert!(matches!(
        get_completion_context(content, pos(2, 1)),
        CompletionContext::Section
    ));
}

#[test]
fn pass4_multipart_file() {
    let content = "POST url\n[Multipart]\navatar: file,";
    assert!(matches!(
        get_completion_context(content, pos(2, 14)),
        CompletionContext::FileBody
    ));
}

#[test]
fn pass4_form_var() {
    let content = "POST url\n[Form]\nemail: {{";
    assert!(matches!(
        get_completion_context(content, pos(2, 10)),
        CompletionContext::VariableAfterDoubleBrace
    ));
}

#[test]
fn pass4_basicauth_var() {
    let content = "GET url\n[BasicAuth]\nadmin: {{";
    assert!(matches!(
        get_completion_context(content, pos(2, 9)),
        CompletionContext::VariableAfterDoubleBrace
    ));
}

// -- Multi-Entry URL Isolation Tests --

#[test]
fn pass4_url_from_post_body() {
    let lines = vec!["POST https://api.com/users", "Content-Type: json", "{", ""];
    assert_eq!(
        find_current_entry_url(&lines, 3),
        Some("https://api.com/users".to_string())
    );
}

#[test]
fn pass4_url_from_get_headers() {
    let lines = vec!["GET https://api.com/items", "Accept: json", ""];
    assert_eq!(
        find_current_entry_url(&lines, 2),
        Some("https://api.com/items".to_string())
    );
}

#[test]
fn pass4_url_from_put_form() {
    let lines = vec!["PUT https://api.com/settings", "[Form]", "key: val", ""];
    assert_eq!(
        find_current_entry_url(&lines, 3),
        Some("https://api.com/settings".to_string())
    );
}

#[test]
fn pass4_url_from_multipart() {
    let lines = vec![
        "POST https://api.com/upload",
        "[Multipart]",
        "file: file,path.txt",
        "",
    ];
    assert_eq!(
        find_current_entry_url(&lines, 3),
        Some("https://api.com/upload".to_string())
    );
}

#[test]
fn pass4_url_from_basicauth() {
    let lines = vec![
        "GET https://api.com/protected",
        "[BasicAuth]",
        "admin: secret",
        "",
    ];
    assert_eq!(
        find_current_entry_url(&lines, 3),
        Some("https://api.com/protected".to_string())
    );
}

#[test]
fn pass4_url_from_cookies() {
    let lines = vec![
        "GET https://api.com/session",
        "[Cookies]",
        "sid: abc123",
        "",
    ];
    assert_eq!(
        find_current_entry_url(&lines, 3),
        Some("https://api.com/session".to_string())
    );
}

#[test]
fn pass4_url_skips_response() {
    let lines = vec!["GET url1", "HTTP 200", "GET url2", ""];
    assert_eq!(find_current_entry_url(&lines, 3), Some("url2".to_string()));
}

#[test]
fn pass4_url_none_at_start() {
    let lines = vec!["# comment", ""];
    assert_eq!(find_current_entry_url(&lines, 1), None);
}

// -- Variable Position Tests --

#[test]
fn pass4_var_in_url() {
    // Method check fires before variable check → MethodUrl
    let content = "GET {{";
    assert!(matches!(
        get_completion_context(content, pos(0, 6)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass4_var_in_header_value() {
    let content = "GET url\nX-Token: {{";
    assert!(matches!(
        get_completion_context(content, pos(1, 12)),
        CompletionContext::VariableAfterDoubleBrace
    ));
}

#[test]
fn pass4_var_in_query() {
    let content = "GET url\n[Query]\npage: {{";
    assert!(matches!(
        get_completion_context(content, pos(2, 9)),
        CompletionContext::VariableAfterDoubleBrace
    ));
}

#[test]
fn pass4_var_in_cookie() {
    let content = "GET url\n[Cookies]\nsid: {{";
    assert!(matches!(
        get_completion_context(content, pos(2, 8)),
        CompletionContext::VariableAfterDoubleBrace
    ));
}

#[test]
fn pass4_var_single_in_url() {
    // Method check fires before variable check → MethodUrl
    let content = "GET {";
    assert!(matches!(
        get_completion_context(content, pos(0, 5)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass4_var_at_line_start_blocked() {
    // {{ at line start: variable check blocked, no method match → General
    let content = "{{host}}";
    assert!(matches!(
        get_completion_context(content, pos(0, 8)),
        CompletionContext::General
    ));
}

#[test]
fn pass4_var_at_line_start_after_request() {
    // {{ at line start: suppressed, falls to General (no completions)
    let content = "POST url\n{{";
    assert!(matches!(
        get_completion_context(content, pos(1, 2)),
        CompletionContext::General
    ));
}

// -- Context Transition Tests --

#[test]
fn pass4_post_header_body_sequence() {
    // POST → header → empty → body start: correct transitions
    let content_header = "POST url\nContent-Type: json";
    assert!(matches!(
        get_completion_context(content_header, pos(1, 19)),
        CompletionContext::ContentTypeValue
    ));
    let content_empty = "POST url\nContent-Type: json\n";
    assert!(matches!(
        get_completion_context(content_empty, pos(2, 0)),
        CompletionContext::AfterRequest
    ));
    let content_body = "POST url\nContent-Type: json\n{";
    assert!(matches!(
        get_completion_context(content_body, pos(2, 1)),
        CompletionContext::JsonBodyStart
    ));
}

#[test]
fn pass4_response_to_section() {
    // HTTP 200 → [Asserts]: correct transition
    let content_resp = "GET url\nHTTP 200\n[Asserts]\n";
    assert!(matches!(
        get_completion_context(content_resp, pos(3, 0)),
        CompletionContext::InAsserts
    ));
}

#[test]
fn pass4_captures_to_new_entry() {
    // [Captures] + content + blank: LineStart
    let content = "GET url\nHTTP 200\n[Captures]\ntoken: jsonpath \"$.token\"\n\n";
    assert!(matches!(
        get_completion_context(content, pos(4, 0)),
        CompletionContext::LineStart
    ));
}

#[test]
fn pass4_options_to_asserts() {
    let content = "GET url\nHTTP 200\n[Options]\nretry: 3\n[Asserts]\n";
    assert!(matches!(
        get_completion_context(content, pos(5, 0)),
        CompletionContext::InAsserts
    ));
}

#[test]
fn pass4_multiple_headers() {
    // Two headers in sequence: both appropriate value contexts
    let content1 = "GET url\nContent-Type: json";
    assert!(matches!(
        get_completion_context(content1, pos(1, 13)),
        CompletionContext::ContentTypeValue
    ));
    let content2 = "GET url\nContent-Type: json\nAccept: ";
    assert!(matches!(
        get_completion_context(content2, pos(2, 8)),
        CompletionContext::ContentTypeValue
    ));
}

#[test]
fn pass4_three_entry_transitions() {
    // Three full request/response blocks: correct LineStart between
    let content = "GET a\nHTTP 200\n\nPOST b\nHTTP 201\n\nDELETE c\nHTTP 204\n\n";
    assert!(matches!(
        get_completion_context(content, pos(2, 0)),
        CompletionContext::LineStart
    ));
    assert!(matches!(
        get_completion_context(content, pos(5, 0)),
        CompletionContext::LineStart
    ));
    assert!(matches!(
        get_completion_context(content, pos(8, 0)),
        CompletionContext::LineStart
    ));
}

// -- Assert/Query Tests --

#[test]
fn pass4_assert_count_filter() {
    let content = "GET url\nHTTP 200\n[Asserts]\njsonpath \"$.data\" count ";
    assert!(matches!(
        get_completion_context(content, pos(3, 25)),
        CompletionContext::AfterQuery
    ));
}

#[test]
fn pass4_assert_iscollection() {
    let content = "GET url\nHTTP 200\n[Asserts]\njsonpath \"$.data\" isCollection";
    assert!(matches!(
        get_completion_context(content, pos(3, 30)),
        CompletionContext::AfterQuery
    ));
}

#[test]
fn pass4_assert_isinteger() {
    let content = "GET url\nHTTP 200\n[Asserts]\njsonpath \"$.total\" isInteger";
    assert!(matches!(
        get_completion_context(content, pos(3, 28)),
        CompletionContext::AfterQuery
    ));
}

// -- Context Tests --

#[test]
fn pass1_empty_file() {
    assert!(matches!(
        get_completion_context("", pos(0, 0)),
        CompletionContext::LineStart
    ));
}

#[test]
fn pass1_comment_line() {
    assert!(matches!(
        get_completion_context("# Petstore CRUD", pos(0, 15)),
        CompletionContext::General
    ));
}

#[test]
fn pass1_after_comment() {
    assert!(matches!(
        get_completion_context("# Petstore\n", pos(1, 0)),
        CompletionContext::LineStart
    ));
}

#[test]
fn pass1_typing_p() {
    let content = "# Petstore\nP";
    assert!(matches!(
        get_completion_context(content, pos(1, 1)),
        CompletionContext::LineStart
    ));
}

#[test]
fn pass1_typing_po() {
    let content = "# Petstore\nPO";
    assert!(matches!(
        get_completion_context(content, pos(1, 2)),
        CompletionContext::LineStart
    ));
}

#[test]
fn pass1_typing_pos() {
    let content = "# Petstore\nPOS";
    assert!(matches!(
        get_completion_context(content, pos(1, 3)),
        CompletionContext::LineStart
    ));
}

#[test]
fn pass1_typing_post() {
    let content = "# Petstore\nPOST";
    assert!(matches!(
        get_completion_context(content, pos(1, 4)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass1_post_space() {
    let content = "# Petstore\nPOST ";
    assert!(matches!(
        get_completion_context(content, pos(1, 5)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass1_post_single_brace() {
    // Method check fires before variable check → MethodUrl
    let content = "# Petstore\nPOST {";
    assert!(matches!(
        get_completion_context(content, pos(1, 6)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass1_post_double_brace() {
    // Method check fires before variable check → MethodUrl
    let content = "# Petstore\nPOST {{";
    assert!(matches!(
        get_completion_context(content, pos(1, 7)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass1_post_host_var() {
    let content = "# Petstore\nPOST {{host}}/v2";
    assert!(matches!(
        get_completion_context(content, pos(1, 19)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass1_post_host_slash() {
    let content = "# Petstore\nPOST {{host}}/";
    assert!(matches!(
        get_completion_context(content, pos(1, 15)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass1_post_full_url() {
    let content = "# Petstore\nPOST {{host}}/v2/pet";
    assert!(matches!(
        get_completion_context(content, pos(1, 21)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass1_after_request_line() {
    let content = "# Petstore\nPOST {{host}}/v2/pet\n";
    assert!(matches!(
        get_completion_context(content, pos(2, 0)),
        CompletionContext::AfterRequest
    ));
}

#[test]
fn pass1_typing_content_type() {
    let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type";
    assert!(matches!(
        get_completion_context(content, pos(2, 12)),
        CompletionContext::InHeaders
    ));
}

#[test]
fn pass1_content_type_colon() {
    let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type: ";
    assert!(matches!(
        get_completion_context(content, pos(2, 15)),
        CompletionContext::ContentTypeValue
    ));
}

#[test]
fn pass1_content_type_value() {
    let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type: application/json";
    assert!(matches!(
        get_completion_context(content, pos(2, 30)),
        CompletionContext::ContentTypeValue
    ));
}

#[test]
fn pass1_after_header() {
    let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type: application/json\n";
    assert!(matches!(
        get_completion_context(content, pos(3, 0)),
        CompletionContext::AfterRequest
    ));
}

#[test]
fn pass1_json_body_open() {
    let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type: application/json\n{";
    assert!(matches!(
        get_completion_context(content, pos(3, 1)),
        CompletionContext::JsonBodyStart
    ));
}

#[test]
fn pass1_json_body_newline() {
    let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type: application/json\n{\n";
    assert!(matches!(
        get_completion_context(content, pos(4, 0)),
        CompletionContext::JsonBody
    ));
}

#[test]
fn pass1_json_body_first_key() {
    let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type: application/json\n{\n  \"";
    assert!(matches!(
        get_completion_context(content, pos(4, 3)),
        CompletionContext::JsonBody
    ));
}

#[test]
fn pass1_json_body_after_first() {
    let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type: application/json\n{\n  \"name\": \"doggie\",";
    assert!(matches!(
        get_completion_context(content, pos(4, 21)),
        CompletionContext::JsonBody
    ));
}

#[test]
fn pass1_json_body_second_line() {
    let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type: application/json\n{\n  \"name\": \"doggie\",\n  ";
    assert!(matches!(
        get_completion_context(content, pos(5, 2)),
        CompletionContext::JsonBody
    ));
}

#[test]
fn pass1_json_body_status() {
    let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type: application/json\n{\n  \"name\": \"doggie\",\n  \"photoUrls\": [],\n  \"status\": \"available\"";
    assert!(matches!(
        get_completion_context(content, pos(6, 24)),
        CompletionContext::JsonBody
    ));
}

#[test]
fn pass1_json_body_close() {
    let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type: application/json\n{\n  \"name\": \"doggie\"\n}";
    assert!(matches!(
        get_completion_context(content, pos(5, 1)),
        CompletionContext::General
    ));
}

#[test]
fn pass1_after_body() {
    let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type: application/json\n{\n  \"name\": \"doggie\"\n}\n";
    assert!(matches!(
        get_completion_context(content, pos(6, 0)),
        CompletionContext::General
    ));
}

#[test]
fn pass1_http_version() {
    let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type: application/json\n{\n  \"name\": \"doggie\"\n}\nHTTP";
    assert!(matches!(
        get_completion_context(content, pos(6, 4)),
        CompletionContext::HttpVersion
    ));
}

#[test]
fn pass1_http_status() {
    let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type: application/json\n{\n  \"name\": \"doggie\"\n}\nHTTP ";
    assert!(matches!(
        get_completion_context(content, pos(6, 5)),
        CompletionContext::HttpStatus
    ));
}

#[test]
fn pass1_http_200() {
    let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type: application/json\n{\n  \"name\": \"doggie\"\n}\nHTTP 200";
    assert!(matches!(
        get_completion_context(content, pos(6, 8)),
        CompletionContext::HttpStatus
    ));
}

#[test]
fn pass1_after_response() {
    let content = "# Petstore\nPOST {{host}}/v2/pet\n{\n  \"name\": \"doggie\"\n}\nHTTP 200\n";
    assert!(matches!(
        get_completion_context(content, pos(6, 0)),
        CompletionContext::AfterResponse
    ));
}

#[test]
fn pass1_section_bracket() {
    let content = "# Petstore\nPOST url\n{\n}\nHTTP 200\n[";
    assert!(matches!(
        get_completion_context(content, pos(5, 1)),
        CompletionContext::Section
    ));
}

#[test]
fn pass1_captures_section() {
    let content = "# Petstore\nPOST url\n{\n}\nHTTP 200\n[Captures]\n";
    assert!(matches!(
        get_completion_context(content, pos(6, 0)),
        CompletionContext::InCaptures
    ));
}

#[test]
fn pass1_capture_typing() {
    let content = "# Petstore\nPOST url\n{\n}\nHTTP 200\n[Captures]\npet_id: ";
    assert!(matches!(
        get_completion_context(content, pos(6, 8)),
        CompletionContext::InCaptures
    ));
}

#[test]
fn pass1_capture_jsonpath() {
    let content = "# Petstore\nPOST url\n{\n}\nHTTP 200\n[Captures]\npet_id: jsonpath ";
    assert!(matches!(
        get_completion_context(content, pos(6, 17)),
        CompletionContext::InCaptures
    ));
}

#[test]
fn pass1_between_entries() {
    let content = "# Petstore\nPOST url\n{\n}\nHTTP 200\n[Captures]\npet_id: jsonpath \"$.id\"\n\n";
    assert!(matches!(
        get_completion_context(content, pos(7, 0)),
        CompletionContext::LineStart
    ));
}

#[test]
fn pass1_get_method() {
    let content = "POST url\nHTTP 200\n\nGET ";
    assert!(matches!(
        get_completion_context(content, pos(3, 4)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass1_get_var_in_url() {
    // Method check fires before variable check → MethodUrl
    let content = "POST url\nHTTP 200\n\nGET {{host}}/v2/pet/{{";
    assert!(matches!(
        get_completion_context(content, pos(3, 22)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass1_get_full_url() {
    let content = "POST url\nHTTP 200\n\nGET {{host}}/v2/pet/{{pet_id}}";
    assert!(matches!(
        get_completion_context(content, pos(3, 31)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass1_asserts_section() {
    let content = "POST url\nHTTP 200\n\nGET url\nHTTP 200\n[Asserts]\n";
    assert!(matches!(
        get_completion_context(content, pos(6, 0)),
        CompletionContext::InAsserts
    ));
}

#[test]
fn pass1_assert_jsonpath() {
    // "jsonpath" without trailing space → InAsserts (is_after_query requires extra chars)
    let content = "POST url\nHTTP 200\n\nGET url\nHTTP 200\n[Asserts]\njsonpath";
    assert!(matches!(
        get_completion_context(content, pos(6, 8)),
        CompletionContext::InAsserts
    ));
}

#[test]
fn pass1_assert_after_query() {
    let content = "POST url\nHTTP 200\n\nGET url\nHTTP 200\n[Asserts]\njsonpath \"$.name\" ";
    assert!(matches!(
        get_completion_context(content, pos(6, 18)),
        CompletionContext::AfterQuery
    ));
}

#[test]
fn pass1_assert_predicate() {
    let content = "POST url\nHTTP 200\n\nGET url\nHTTP 200\n[Asserts]\njsonpath \"$.name\" == ";
    assert!(matches!(
        get_completion_context(content, pos(6, 21)),
        CompletionContext::AfterQuery
    ));
}

#[test]
fn pass1_second_assert() {
    let content =
        "POST url\nHTTP 200\n\nGET url\nHTTP 200\n[Asserts]\njsonpath \"$.name\" == \"doggie\"\n";
    assert!(matches!(
        get_completion_context(content, pos(7, 0)),
        CompletionContext::InAsserts
    ));
}

#[test]
fn pass1_put_method() {
    let content = "GET url\nHTTP 200\n\nPUT ";
    assert!(matches!(
        get_completion_context(content, pos(3, 4)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass1_put_body_start() {
    let content = "GET url\nHTTP 200\n\nPUT url\nContent-Type: json\n{";
    assert!(matches!(
        get_completion_context(content, pos(5, 1)),
        CompletionContext::JsonBodyStart
    ));
}

#[test]
fn pass1_put_body_var() {
    let content = "GET url\nHTTP 200\n\nPUT url\n{\n  \"id\": {{";
    assert!(matches!(
        get_completion_context(content, pos(5, 10)),
        CompletionContext::VariableAfterDoubleBrace
    ));
}

#[test]
fn pass1_delete_method() {
    let content = "GET url\nHTTP 200\n\nDELETE ";
    assert!(matches!(
        get_completion_context(content, pos(3, 7)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass1_delete_url() {
    let content = "GET url\nHTTP 200\n\nDELETE {{host}}/v2/pet/{{pet_id}}";
    assert!(matches!(
        get_completion_context(content, pos(3, 34)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass1_defined_keys_filter() {
    let lines = vec!["{", "  \"name\": \"doggie\",", "  \"photoUrls\": [],", ""];
    let keys = find_defined_json_keys(&lines, 3);
    assert!(keys.contains(&"name".to_string()));
    assert!(keys.contains(&"photoUrls".to_string()));
}

// -- Context Tests --

#[test]
fn pass2_comment() {
    assert!(matches!(
        get_completion_context("# Book train\n", pos(1, 0)),
        CompletionContext::LineStart
    ));
}

#[test]
fn pass2_post_space() {
    assert!(matches!(
        get_completion_context("POST ", pos(0, 5)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass2_url_single_brace() {
    // Method check fires before variable check → MethodUrl
    assert!(matches!(
        get_completion_context("POST {", pos(0, 6)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass2_url_double_brace() {
    // Method check fires before variable check → MethodUrl
    assert!(matches!(
        get_completion_context("POST {{", pos(0, 7)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass2_url_complete() {
    assert!(matches!(
        get_completion_context("POST {{api_base}}/bookings", pos(0, 26)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass2_after_post() {
    let content = "POST {{api_base}}/bookings\n";
    assert!(matches!(
        get_completion_context(content, pos(1, 0)),
        CompletionContext::AfterRequest
    ));
}

#[test]
fn pass2_auth_typing() {
    let content = "POST {{api_base}}/bookings\nAuthorization";
    assert!(matches!(
        get_completion_context(content, pos(1, 13)),
        CompletionContext::InHeaders
    ));
}

#[test]
fn pass2_auth_colon() {
    let content = "POST {{api_base}}/bookings\nAuthorization: ";
    assert!(matches!(
        get_completion_context(content, pos(1, 15)),
        CompletionContext::AuthorizationValue
    ));
}

#[test]
fn pass2_auth_bearer_text() {
    let content = "POST {{api_base}}/bookings\nAuthorization: Bearer ";
    assert!(matches!(
        get_completion_context(content, pos(1, 22)),
        CompletionContext::AuthorizationValue
    ));
}

#[test]
fn pass2_auth_var() {
    let content = "POST {{api_base}}/bookings\nAuthorization: Bearer {{";
    assert!(matches!(
        get_completion_context(content, pos(1, 24)),
        CompletionContext::VariableAfterDoubleBrace
    ));
}

#[test]
fn pass2_after_auth_header() {
    let content = "POST {{api_base}}/bookings\nAuthorization: Bearer {{token}}\nContent-Type: application/json\n";
    assert!(matches!(
        get_completion_context(content, pos(3, 0)),
        CompletionContext::AfterRequest
    ));
}

#[test]
fn pass2_body_open() {
    let content = "POST {{api_base}}/bookings\nContent-Type: application/json\n{";
    assert!(matches!(
        get_completion_context(content, pos(2, 1)),
        CompletionContext::JsonBodyStart
    ));
}

#[test]
fn pass2_inside_body() {
    let content = "POST {{api_base}}/bookings\nContent-Type: application/json\n{\n";
    assert!(matches!(
        get_completion_context(content, pos(3, 0)),
        CompletionContext::JsonBody
    ));
}

#[test]
fn pass2_trip_id_var() {
    let content =
        "POST {{api_base}}/bookings\nContent-Type: application/json\n{\n  \"trip_id\": \"{{";
    assert!(matches!(
        get_completion_context(content, pos(3, 17)),
        CompletionContext::VariableAfterDoubleBrace
    ));
}

#[test]
fn pass2_body_boolean() {
    let content =
        "POST {{api_base}}/bookings\n{\n  \"trip_id\": \"abc\",\n  \"has_bicycle\": true,";
    assert!(matches!(
        get_completion_context(content, pos(3, 24)),
        CompletionContext::JsonBody
    ));
}

#[test]
fn pass2_body_close() {
    let content = "POST {{api_base}}/bookings\n{\n  \"trip_id\": \"abc\"\n}";
    assert!(matches!(
        get_completion_context(content, pos(3, 1)),
        CompletionContext::General
    ));
}

#[test]
fn pass2_http_201() {
    let content = "POST url\n{\n}\nHTTP 201";
    assert!(matches!(
        get_completion_context(content, pos(3, 8)),
        CompletionContext::HttpStatus
    ));
}

#[test]
fn pass2_captures() {
    let content = "POST url\n{\n}\nHTTP 201\n[Captures]\n";
    assert!(matches!(
        get_completion_context(content, pos(5, 0)),
        CompletionContext::InCaptures
    ));
}

#[test]
fn pass2_capture_booking() {
    let content = "POST url\n{\n}\nHTTP 201\n[Captures]\nbooking_id: jsonpath ";
    assert!(matches!(
        get_completion_context(content, pos(5, 21)),
        CompletionContext::InCaptures
    ));
}

#[test]
fn pass2_between_entries() {
    let content = "POST url\n{\n}\nHTTP 201\n[Captures]\nbooking_id: jsonpath \"$.id\"\n\n";
    assert!(matches!(
        get_completion_context(content, pos(6, 0)),
        CompletionContext::LineStart
    ));
}

#[test]
fn pass2_payment_post() {
    let content = "POST url\nHTTP 201\n\nPOST ";
    assert!(matches!(
        get_completion_context(content, pos(3, 5)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass2_payment_url_var() {
    // Method check fires before variable check → MethodUrl
    let content = "POST url\nHTTP 201\n\nPOST {{api_base}}/bookings/{{";
    assert!(matches!(
        get_completion_context(content, pos(3, 31)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass2_payment_full_url() {
    let content = "POST url\nHTTP 201\n\nPOST {{api_base}}/bookings/{{booking_id}}/payment";
    assert!(matches!(
        get_completion_context(content, pos(3, 51)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass2_payment_auth_var() {
    let content = "POST url\nHTTP 201\n\nPOST {{api_base}}/bookings/{{booking_id}}/payment\nAuthorization: Bearer {{";
    assert!(matches!(
        get_completion_context(content, pos(4, 24)),
        CompletionContext::VariableAfterDoubleBrace
    ));
}

#[test]
fn pass2_payment_body_start() {
    let content = "POST url\nHTTP 201\n\nPOST payment_url\nContent-Type: json\n{";
    assert!(matches!(
        get_completion_context(content, pos(5, 1)),
        CompletionContext::JsonBodyStart
    ));
}

#[test]
fn pass2_payment_inside() {
    let content = "POST url\nHTTP 201\n\nPOST payment_url\n{\n";
    assert!(matches!(
        get_completion_context(content, pos(5, 0)),
        CompletionContext::JsonBody
    ));
}

#[test]
fn pass2_payment_amount() {
    let content = "POST url\nHTTP 201\n\nPOST payment_url\n{\n  \"amount\": 49.99,";
    assert!(matches!(
        get_completion_context(content, pos(5, 18)),
        CompletionContext::JsonBody
    ));
}

#[test]
fn pass2_payment_close() {
    let content = "POST url\nHTTP 201\n\nPOST payment_url\n{\n  \"amount\": 49.99\n}";
    assert!(matches!(
        get_completion_context(content, pos(6, 1)),
        CompletionContext::General
    ));
}

#[test]
fn pass2_payment_response() {
    let content = "POST url\nHTTP 201\n\nPOST payment_url\n{\n}\nHTTP";
    assert!(matches!(
        get_completion_context(content, pos(6, 4)),
        CompletionContext::HttpVersion
    ));
}

#[test]
fn pass2_payment_status() {
    let content = "POST url\nHTTP 201\n\nPOST payment_url\n{\n}\nHTTP 200";
    assert!(matches!(
        get_completion_context(content, pos(6, 8)),
        CompletionContext::HttpStatus
    ));
}

#[test]
fn pass2_payment_asserts() {
    let content = "POST url\nHTTP 201\n\nPOST payment_url\n{\n}\nHTTP 200\n[Asserts]\n";
    assert!(matches!(
        get_completion_context(content, pos(8, 0)),
        CompletionContext::InAsserts
    ));
}

#[test]
fn pass2_assert_jsonpath_status() {
    let content =
        "POST url\nHTTP 201\n\nPOST payment_url\n{\n}\nHTTP 200\n[Asserts]\njsonpath \"$.status\" ";
    assert!(matches!(
        get_completion_context(content, pos(8, 20)),
        CompletionContext::AfterQuery
    ));
}

#[test]
fn pass2_find_url_booking() {
    let lines = vec!["POST {{api_base}}/bookings", "Content-Type: json", "{", ""];
    assert_eq!(
        find_current_entry_url(&lines, 3),
        Some("{{api_base}}/bookings".to_string())
    );
}

#[test]
fn pass2_find_url_payment() {
    let lines = vec![
        "POST {{api_base}}/bookings",
        "HTTP 201",
        "",
        "POST {{api_base}}/bookings/{{booking_id}}/payment",
        "{",
        "",
    ];
    assert_eq!(
        find_current_entry_url(&lines, 5),
        Some("{{api_base}}/bookings/{{booking_id}}/payment".to_string())
    );
}

#[test]
fn pass2_defined_keys_payment() {
    let lines = vec!["{", "  \"amount\": 49.99,", "  \"currency\": \"USD\",", ""];
    let keys = find_defined_json_keys(&lines, 3);
    assert!(keys.contains(&"amount".to_string()));
    assert!(keys.contains(&"currency".to_string()));
}

#[test]
fn pass2_body_started_payment() {
    let lines = vec!["POST payment_url", "{", "  \"amount\": 49.99", ""];
    assert_eq!(has_body_started(&lines, 3), (true, Some("json")));
}

#[test]
fn pass2_json_body_detection() {
    let lines = vec!["POST payment_url", "{", "  \"amount\": 49.99", ""];
    assert!(is_in_json_body(&lines, 3));
}

#[test]
fn pass2_json_body_after_close() {
    let lines = vec!["POST payment_url", "{", "  \"amount\": 49.99", "}", ""];
    assert!(!is_in_json_body(&lines, 4));
}

// -- Context Tests --

#[test]
fn pass3_post_events() {
    let content = "POST {{museum_api}}/special-events";
    assert!(matches!(
        get_completion_context(content, pos(0, 34)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass3_after_post() {
    let content = "POST {{museum_api}}/special-events\n";
    assert!(matches!(
        get_completion_context(content, pos(1, 0)),
        CompletionContext::AfterRequest
    ));
}

#[test]
fn pass3_auth_value() {
    let content = "POST {{museum_api}}/special-events\nAuthorization: ";
    assert!(matches!(
        get_completion_context(content, pos(1, 15)),
        CompletionContext::AuthorizationValue
    ));
}

#[test]
fn pass3_body_start() {
    let content = "POST {{museum_api}}/special-events\nContent-Type: json\n{";
    assert!(matches!(
        get_completion_context(content, pos(2, 1)),
        CompletionContext::JsonBodyStart
    ));
}

#[test]
fn pass3_body_name() {
    let content = "POST {{museum_api}}/special-events\n{\n  \"name\": \"Impressionist Masters\",";
    assert!(matches!(
        get_completion_context(content, pos(2, 35)),
        CompletionContext::JsonBody
    ));
}

#[test]
fn pass3_body_location() {
    let content =
        "POST {{museum_api}}/special-events\n{\n  \"name\": \"x\",\n  \"location\": \"West Wing\",";
    assert!(matches!(
        get_completion_context(content, pos(3, 25)),
        CompletionContext::JsonBody
    ));
}

#[test]
fn pass3_body_eventtype() {
    let content = "POST {{museum_api}}/special-events\n{\n  \"name\": \"x\",\n  \"location\": \"y\",\n  \"eventType\": \"event\",";
    assert!(matches!(
        get_completion_context(content, pos(4, 22)),
        CompletionContext::JsonBody
    ));
}

#[test]
fn pass3_body_price() {
    let content = "POST {{museum_api}}/special-events\n{\n  \"name\": \"x\",\n  \"location\": \"y\",\n  \"eventType\": \"event\",\n  \"price\": 25.00";
    assert!(matches!(
        get_completion_context(content, pos(5, 14)),
        CompletionContext::JsonBody
    ));
}

#[test]
fn pass3_body_close() {
    let content = "POST {{museum_api}}/special-events\n{\n  \"name\": \"x\"\n}";
    assert!(matches!(
        get_completion_context(content, pos(3, 1)),
        CompletionContext::General
    ));
}

#[test]
fn pass3_http_201() {
    let content = "POST url\n{\n}\nHTTP 201";
    assert!(matches!(
        get_completion_context(content, pos(3, 8)),
        CompletionContext::HttpStatus
    ));
}

#[test]
fn pass3_captures() {
    let content = "POST url\n{\n}\nHTTP 201\n[Captures]\n";
    assert!(matches!(
        get_completion_context(content, pos(5, 0)),
        CompletionContext::InCaptures
    ));
}

#[test]
fn pass3_capture_event_id() {
    let content = "POST url\n{\n}\nHTTP 201\n[Captures]\nevent_id: jsonpath";
    assert!(matches!(
        get_completion_context(content, pos(5, 18)),
        CompletionContext::InCaptures
    ));
}

#[test]
fn pass3_asserts_section() {
    let content = "POST url\nHTTP 200\n[Asserts]\n";
    assert!(matches!(
        get_completion_context(content, pos(3, 0)),
        CompletionContext::InAsserts
    ));
}

#[test]
fn pass3_assert_status_query() {
    // "status" without trailing space → InAsserts (is_after_query requires len > keyword.len())
    let content = "POST url\nHTTP 200\n[Asserts]\nstatus";
    assert!(matches!(
        get_completion_context(content, pos(3, 6)),
        CompletionContext::InAsserts
    ));
}

#[test]
fn pass3_assert_status_predicate() {
    let content = "POST url\nHTTP 200\n[Asserts]\nstatus == ";
    assert!(matches!(
        get_completion_context(content, pos(3, 10)),
        CompletionContext::AfterQuery
    ));
}

#[test]
fn pass3_assert_jsonpath_name() {
    let content = "POST url\nHTTP 200\n[Asserts]\njsonpath \"$.name\" ";
    assert!(matches!(
        get_completion_context(content, pos(3, 18)),
        CompletionContext::AfterQuery
    ));
}

#[test]
fn pass3_assert_isnumber() {
    let content = "POST url\nHTTP 200\n[Asserts]\njsonpath \"$.price\" isNumber";
    assert!(matches!(
        get_completion_context(content, pos(3, 27)),
        CompletionContext::AfterQuery
    ));
}

#[test]
fn pass3_assert_header_query() {
    let content = "POST url\nHTTP 200\n[Asserts]\nheader \"Content-Type\" ";
    assert!(matches!(
        get_completion_context(content, pos(3, 23)),
        CompletionContext::AfterQuery
    ));
}

#[test]
fn pass3_assert_contains() {
    let content = "POST url\nHTTP 200\n[Asserts]\nheader \"Content-Type\" contains ";
    assert!(matches!(
        get_completion_context(content, pos(3, 32)),
        CompletionContext::AfterQuery
    ));
}

#[test]
fn pass3_assert_duration() {
    // "duration" without trailing space → InAsserts
    let content = "POST url\nHTTP 200\n[Asserts]\nduration";
    assert!(matches!(
        get_completion_context(content, pos(3, 8)),
        CompletionContext::InAsserts
    ));
}

#[test]
fn pass3_assert_duration_pred() {
    let content = "POST url\nHTTP 200\n[Asserts]\nduration < ";
    assert!(matches!(
        get_completion_context(content, pos(3, 11)),
        CompletionContext::AfterQuery
    ));
}

#[test]
fn pass3_between_entries_2() {
    let content = "POST url\nHTTP 200\n[Asserts]\nstatus == 200\n\n";
    assert!(matches!(
        get_completion_context(content, pos(4, 0)),
        CompletionContext::LineStart
    ));
}

#[test]
fn pass3_ticket_post() {
    let content = "POST url\nHTTP 201\n\nPOST {{museum_api}}/tickets";
    assert!(matches!(
        get_completion_context(content, pos(3, 29)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass3_ticket_body_start() {
    let content = "POST url\nHTTP 201\n\nPOST {{museum_api}}/tickets\nContent-Type: json\n{";
    assert!(matches!(
        get_completion_context(content, pos(5, 1)),
        CompletionContext::JsonBodyStart
    ));
}

#[test]
fn pass3_ticket_inside() {
    let content = "POST url\nHTTP 201\n\nPOST {{museum_api}}/tickets\n{\n";
    assert!(matches!(
        get_completion_context(content, pos(5, 0)),
        CompletionContext::JsonBody
    ));
}

#[test]
fn pass3_ticket_var_in_value() {
    let content = "POST url\nHTTP 201\n\nPOST {{museum_api}}/tickets\n{\n  \"eventId\": \"{{";
    assert!(matches!(
        get_completion_context(content, pos(5, 16)),
        CompletionContext::VariableAfterDoubleBrace
    ));
}

#[test]
fn pass3_ticket_asserts() {
    let content = "POST url\nHTTP 201\n\nPOST ticket_url\n{\n}\nHTTP 200\n[Asserts]\n";
    assert!(matches!(
        get_completion_context(content, pos(8, 0)),
        CompletionContext::InAsserts
    ));
}

#[test]
fn pass3_assert_exists() {
    let content = "POST url\nHTTP 200\n[Asserts]\njsonpath \"$.ticketId\" exists";
    assert!(matches!(
        get_completion_context(content, pos(3, 28)),
        CompletionContext::AfterQuery
    ));
}

#[test]
fn pass3_assert_isstring() {
    let content = "POST url\nHTTP 200\n[Asserts]\njsonpath \"$.ticketId\" isString";
    assert!(matches!(
        get_completion_context(content, pos(3, 30)),
        CompletionContext::AfterQuery
    ));
}

#[test]
fn pass3_get_method() {
    let content = "POST url\nHTTP 201\n\nGET ";
    assert!(matches!(
        get_completion_context(content, pos(3, 4)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass3_get_var_url() {
    // Method check fires before variable check → MethodUrl
    let content = "POST url\nHTTP 201\n\nGET {{museum_api}}/special-events/{{";
    assert!(matches!(
        get_completion_context(content, pos(3, 38)),
        CompletionContext::MethodUrl
    ));
}

#[test]
fn pass3_get_response() {
    let content = "POST url\nHTTP 201\n\nGET url\nHTTP 200";
    assert!(matches!(
        get_completion_context(content, pos(4, 8)),
        CompletionContext::HttpStatus
    ));
}

#[test]
fn pass3_options_section() {
    let content = "GET url\n[Options]\n";
    assert!(matches!(
        get_completion_context(content, pos(2, 0)),
        CompletionContext::InOptions
    ));
}

#[test]
fn pass3_option_retry() {
    let content = "GET url\n[Options]\nretry: ";
    assert!(matches!(
        get_completion_context(content, pos(2, 7)),
        CompletionContext::InOptions
    ));
}

#[test]
fn pass3_option_interval() {
    let content = "GET url\n[Options]\nretry-interval: ";
    assert!(matches!(
        get_completion_context(content, pos(2, 16)),
        CompletionContext::InOptions
    ));
}

#[test]
fn pass3_asserts_after_options() {
    let content = "GET url\nHTTP 200\n[Options]\nretry: 3\n[Asserts]\n";
    assert!(matches!(
        get_completion_context(content, pos(5, 0)),
        CompletionContext::InAsserts
    ));
}

#[test]
fn pass3_final_assert() {
    let content = "GET url\nHTTP 200\n[Asserts]\njsonpath \"$.name\" ";
    assert!(matches!(
        get_completion_context(content, pos(3, 18)),
        CompletionContext::AfterQuery
    ));
}

#[test]
fn pass3_keys_event_body() {
    let lines = vec![
        "{",
        "  \"name\": \"x\",",
        "  \"location\": \"y\",",
        "  \"eventType\": \"event\",",
        "  \"price\": 25.00,",
        "",
    ];
    let keys = find_defined_json_keys(&lines, 5);
    assert!(keys.contains(&"name".to_string()));
    assert!(keys.contains(&"location".to_string()));
    assert!(keys.contains(&"eventType".to_string()));
    assert!(keys.contains(&"price".to_string()));
    assert_eq!(keys.len(), 4);
}

#[test]
fn prop_key_cursor_on_key_name() {
    let line = r#"  "email": "user@example.com","#;
    let result = get_json_property_key_at_position(line, 5);
    assert!(result.is_some());
    let (name, start, end) = result.unwrap();
    assert_eq!(name, "email");
    assert_eq!(start, 2); // opening quote
    assert_eq!(end, 9); // after closing quote
}

#[test]
fn prop_key_cursor_on_opening_quote() {
    let line = r#"  "name": "value","#;
    let result = get_json_property_key_at_position(line, 2);
    assert!(result.is_some());
    assert_eq!(result.unwrap().0, "name");
}

#[test]
fn prop_key_cursor_on_closing_quote() {
    let line = r#"  "name": "value","#;
    let result = get_json_property_key_at_position(line, 6);
    assert!(result.is_some());
    assert_eq!(result.unwrap().0, "name");
}

#[test]
fn prop_key_cursor_on_value_returns_none() {
    let line = r#"  "name": "value","#;
    // cursor at position 12 is inside "value"
    let result = get_json_property_key_at_position(line, 12);
    assert!(result.is_none());
}

#[test]
fn prop_key_empty_line() {
    let result = get_json_property_key_at_position("", 0);
    assert!(result.is_none());
}

#[test]
fn prop_key_string_without_colon() {
    let line = r#"  "just a string value""#;
    let result = get_json_property_key_at_position(line, 5);
    assert!(result.is_none());
}

#[test]
fn prop_key_cursor_on_colon() {
    let line = r#"  "age": 25,"#;
    let result = get_json_property_key_at_position(line, 7);
    assert!(result.is_some());
    assert_eq!(result.unwrap().0, "age");
}

#[test]
fn prop_key_multiple_keys_second() {
    // Not a realistic JSON line, but tests multi-match
    let line = r#""a": 1, "b": 2"#;
    let result = get_json_property_key_at_position(line, 9);
    assert!(result.is_some());
    assert_eq!(result.unwrap().0, "b");
}
