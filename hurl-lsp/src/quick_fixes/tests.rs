use super::*;
use crate::context::tests::pos;

#[test]
fn quick_fixes_change_a_misspelled_variable_and_an_older_name() {
    let uri = Url::parse("file:///p/a.hurl").unwrap();
    let lines = ["GET {{hots}}/a", "jsonpath \"$.a\" decode \"utf-8\""];
    let diags = vec![
        Diagnostic {
            range: Range {
                start: pos(0, 4),
                end: pos(0, 12),
            },
            message: "Variable `hots` is used but not defined.".into(),
            ..Default::default()
        },
        Diagnostic {
            range: Range {
                start: pos(1, 15),
                end: pos(1, 21),
            },
            message: "`decode` is an older name of the `charsetDecode` filter.".into(),
            ..Default::default()
        },
    ];
    let known = vec!["host".to_string(), "token".to_string()];
    let actions = quick_fixes(&uri, &lines, &diags, &known);
    let titles: Vec<String> = actions
        .iter()
        .map(|a| match a {
            CodeActionOrCommand::CodeAction(c) => c.title.clone(),
            CodeActionOrCommand::Command(c) => c.title.clone(),
        })
        .collect();
    assert_eq!(
        titles,
        vec!["Change to {{host}}", "Change to charsetDecode"]
    );
    let CodeActionOrCommand::CodeAction(fix) = &actions[0] else {
        panic!()
    };
    let edits = &fix.edit.as_ref().unwrap().changes.as_ref().unwrap()[&uri];
    assert_eq!(edits[0].range.start, pos(0, 6));
    assert_eq!(edits[0].range.end, pos(0, 10));
    assert_eq!(edits[0].new_text, "host");
}
