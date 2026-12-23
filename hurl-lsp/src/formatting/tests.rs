use super::*;

#[test]
fn formats_in_process() {
    let out = format_hurl("GET   https://example.org\nHTTP   200\n").unwrap();
    assert_eq!(out, "GET https://example.org\nHTTP 200\n");
}

#[test]
fn formats_crlf_files() {
    let out = format_hurl("GET   https://example.org\r\nHTTP   200\r\n").unwrap();
    assert_eq!(
        out.replace("\r\n", "\n"),
        "GET https://example.org\nHTTP 200\n"
    );
}

#[test]
fn leaves_unparseable_content_alone() {
    assert!(format_hurl("GET\n{{{").is_none());
}
