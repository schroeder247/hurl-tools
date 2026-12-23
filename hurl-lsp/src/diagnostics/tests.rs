use super::*;
use crate::context::tests::pos;
use crate::variables::{VariableInfo, VariableLocation, VariableSource};

#[test]
fn xml_body_variables_are_flagged_as_not_filled() {
    let src =
        "POST http://x/orders\n<order id=\"{{order_id}}\">\n  <note>{{note}}</note>\n</order>\n";
    let lines: Vec<&str> = src.lines().collect();
    let xml = "<order id=\"{{order_id}}\">\n  <note>{{note}}</note>\n</order>";
    let d = xml_template_hints(xml, 1, &lines);
    assert_eq!(d.len(), 2);
    assert_eq!(
        d[0].range.start,
        Position {
            line: 1,
            character: 11
        }
    );
    assert_eq!(
        d[0].range.end,
        Position {
            line: 1,
            character: 23
        }
    );
    assert_eq!(d[1].range.start.line, 2);
    assert_eq!(d[0].severity, Some(DiagnosticSeverity::WARNING));
}

#[test]
fn xml_valid() {
    assert!(validate_xml_syntax("<root><child/></root>").is_ok());
}

#[test]
fn xml_unclosed_tag() {
    // quick_xml tolerates unclosed tags at EOF; use a clearly malformed construct instead
    assert!(validate_xml_syntax("<root><child></root>").is_err());
}

#[test]
fn xml_mismatched_tags() {
    assert!(validate_xml_syntax("<root></child>").is_err());
}

#[test]
fn xml_empty_string() {
    assert!(validate_xml_syntax("").is_ok());
}

#[test]
fn an_inline_query_value_that_needs_encoding_is_flagged() {
    let mut vars = HashMap::new();
    for (name, value) in [
        ("user", "o'brien x"),
        ("limit", "10"),
        ("cuid", "<captured>"),
    ] {
        let mut info = VariableInfo::new();
        info.add_source(VariableLocation {
            uri: Url::parse("file:///p/.hurl/.env").unwrap(),
            line: 0,
            column: 0,
            value: value.to_string(),
            source: VariableSource::EnvFile,
            file_name: ".env".to_string(),
            level: 0,
        });
        vars.insert(name.to_string(), info);
    }
    let lines = [
        "GET {{host}}/pets?b={{user}}&limit={{limit}}",
        "b: {{user}}",
        "GET {{user}}/x",
        // A capture's value is unknown until the run.
        "GET {{host}}/x?u={{cuid}}",
    ];
    let d = inline_query_diagnostics(&lines, &vars);
    assert_eq!(d.len(), 1, "{d:?}");
    assert_eq!(d[0].range.start, pos(0, 20));
    assert_eq!(d[0].range.end, pos(0, 28));
    assert!(d[0].message.contains("[Query]"));
}
