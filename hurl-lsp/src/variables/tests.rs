use super::*;

#[test]
fn selected_profile_wins_and_other_profiles_never_do() {
    let loc = |source: VariableSource, value: &str, level: usize| VariableLocation {
        uri: Url::parse("file:///p/.hurl/settings.json").unwrap(),
        line: 0,
        column: 0,
        value: value.to_string(),
        source,
        file_name: String::new(),
        level,
    };
    // No profile selected: .env wins over every profile, as in a run.
    let mut info = VariableInfo::new();
    info.add_source(loc(
        VariableSource::HurlConfigProfile("dev".into()),
        "dev",
        1,
    ));
    info.add_source(loc(VariableSource::EnvFile, "env", 1));
    info.add_source(loc(VariableSource::System, "sys", 0));
    assert_eq!(info.effective().unwrap().value, "env");
    // The selected profile wins over settings and nearer levels, not over captures.
    info.add_source(loc(VariableSource::HurlConfig, "inline", 2));
    info.add_source(loc(
        VariableSource::SelectedProfile("staging".into()),
        "stg",
        1,
    ));
    assert_eq!(info.effective().unwrap().value, "stg");
    info.add_source(loc(VariableSource::HurlCapture, "cap", 0));
    assert_eq!(info.effective().unwrap().value, "cap");
    // Only an unselected profile sets it: shown, for completion and hover.
    let mut only = VariableInfo::new();
    only.add_source(loc(
        VariableSource::HurlConfigProfile("dev".into()),
        "dev",
        1,
    ));
    assert_eq!(only.effective().unwrap().value, "dev");
}

#[test]
fn variable_files_are_the_ones_that_define_variables() {
    assert!(defines_variables("/p/.hurl/.env"));
    assert!(defines_variables("/p/.hurl/.env.local"));
    assert!(defines_variables("/p/.hurl/settings.json"));
    assert!(defines_variables("/p/api/users.hurl"));
    assert!(!defines_variables("/p/package.json"));
    assert!(!defines_variables("/p/settings.json"));
    assert!(!defines_variables("/p/.hurl/schemas/users.schema.json"));
}

#[test]
fn dotenv_lines_read_like_runs_and_never_panic() {
    assert_eq!(dotenv::pair("host=http://x"), Some(("host", "http://x")));
    assert_eq!(dotenv::pair("export token = abc "), Some(("token", "abc")));
    assert_eq!(dotenv::pair("q=\"a b\""), Some(("q", "a b")));
    assert_eq!(dotenv::pair("q='a b'"), Some(("q", "a b")));
    assert_eq!(dotenv::pair("eq=a=b"), Some(("eq", "a=b")));
    // Half-typed values: a lone quote is kept, not sliced (this used to panic).
    assert_eq!(dotenv::pair("lone=\""), Some(("lone", "\"")));
    assert_eq!(dotenv::pair("lone='"), Some(("lone", "'")));
    assert_eq!(dotenv::pair("empty=\"\""), Some(("empty", "")));
    assert_eq!(dotenv::pair("# c=1"), None);
    assert_eq!(dotenv::pair("=x"), None);
    assert_eq!(dotenv::pair("no equals"), None);
}

#[test]
fn system_variable_maps_hurl_prefixes() {
    assert_eq!(
        system_variable("HURL_SECRET_token", "s3cret".into()),
        Some(("token".into(), "<secret>".into()))
    );
    assert_eq!(
        system_variable("HURL_VARIABLE_host", "h".into()),
        Some(("host".into(), "h".into()))
    );
    assert_eq!(system_variable("HURL_HOST", "h".into()), None);
    assert_eq!(system_variable("HURL_TOOLS_LOG", "debug".into()), None);
    assert_eq!(system_variable("HURL_VERBOSE", "1".into()), None);
    assert_eq!(system_variable("HURL_SECRET_", "x".into()), None);
    assert_eq!(system_variable("PATH", "x".into()), None);
}
