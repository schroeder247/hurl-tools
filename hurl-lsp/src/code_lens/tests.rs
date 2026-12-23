use super::*;

#[test]
fn finds_hook_comments_right_above_a_request() {
    let lines = [
        "GET {{host}}/a",
        "HTTP 200",
        "",
        "# @name b",
        "# @after check.js",
        "GET {{host}}/b",
        "HTTP *",
    ];
    assert!(hook_comment_above(&lines, 5, "after"));
    assert!(!hook_comment_above(&lines, 5, "before"));
    assert!(!hook_comment_above(&lines, 0, "after"));
}
