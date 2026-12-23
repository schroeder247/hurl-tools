use super::*;
use std::fs;

fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join(".hurl")).unwrap();
    for (path, text) in files {
        let p = dir.path().join(path);
        fs::create_dir_all(p.parent().unwrap()).unwrap();
        fs::write(p, text).unwrap();
    }
    dir
}

fn codes(findings: &[Finding]) -> Vec<(String, &'static str, u32)> {
    findings
        .iter()
        .map(|f| (f.file.clone(), f.code, f.line))
        .collect()
}

#[test]
fn a_clean_project_has_no_findings() {
    let dir = project(&[
        (
            ".hurl/settings.json",
            r#"{ "variables": { "inline": { "host": "http://x" } }, "profiles": { "dev": { "insecure": true } } }"#,
        ),
        (
            ".hurl/.env",
            "# base\nhost=http://localhost\nAPI-KEY=\"a b\"\nexport token=t\n",
        ),
        (".hurl/.env.dev", "host=http://dev\n"),
    ]);
    assert!(
        check_project(dir.path()).is_empty(),
        "{:?}",
        check_project(dir.path())
    );
}

#[test]
fn unknown_settings_suggest_the_nearest_name_at_the_key() {
    let dir = project(&[(
        ".hurl/settings.json",
        "{\n  \"htpp\": { \"insecure\": true },\n  \"run\": { \"retyr\": 2 }\n}\n",
    )]);
    let f = check_project(dir.path());
    let top = f
        .iter()
        .find(|f| f.message.contains("htpp"))
        .expect("htpp reported");
    assert_eq!((top.line, top.column, top.end_column), (1, 2, 8), "{top:?}");
    assert_eq!(top.suggestion.as_deref(), Some("http"));
    assert_eq!(top.kind, Kind::Schema);
    let nested = f
        .iter()
        .find(|f| f.message.contains("retyr"))
        .expect("retyr reported");
    assert_eq!(nested.suggestion.as_deref(), Some("retry"), "{nested:?}");
    assert_eq!(nested.line, 2);
}

#[test]
fn wrong_types_are_errors_at_the_value() {
    let dir = project(&[(".hurl/settings.json", "{ \"run\": { \"jobs\": \"four\" } }")]);
    let f = check_project(dir.path());
    assert_eq!(codes(&f), vec![(".hurl/settings.json".into(), "schema", 0)]);
    assert!(f[0].message.starts_with("run.jobs: "), "{}", f[0].message);
    assert_eq!(f[0].column, 19);
}

#[test]
fn invalid_json_is_reported_where_it_breaks() {
    let dir = project(&[(
        ".hurl/settings.json",
        "{\n  \"run\": { \"jobs\": 2 \"x\": 1 }\n}",
    )]);
    let f = check_project(dir.path());
    assert_eq!(f[0].code, "invalid-json");
    assert_eq!(f[0].line, 1);
}

#[test]
fn settings_json_is_jsonc_like_vs_code_settings() {
    let text = "\u{feff}{\n  // comment\n  \"run\": { \"jobs\": 2, /* two */ },\n}\n";
    let dir = project(&[(".hurl/settings.json", text)]);
    let f = check_project(dir.path());
    assert!(f.is_empty(), "{f:?}");
}

#[test]
fn missing_files_scripts_and_sources_are_reported() {
    let dir = project(&[(
        ".hurl/settings.json",
        r#"{
  "$schema": "./schemas/nope.json",
  "variables": { "files": ["vars.env", "{{dir}}/x.env"], "secretsFile": "secrets.env" },
  "scripts": { "before": ["auth.js"] },
  "sync": { "sources": [ { "name": "api", "from": "api.yaml" }, { "from": "https://x/api.yaml" }, { "name": "api", "from": "https://y" } ] }
}"#,
    )]);
    let f = check_project(dir.path());
    let got: BTreeSet<&str> = f.iter().map(|f| f.code).collect();
    for code in [
        "schema-unreachable",
        "missing-file",
        "missing-script",
        "missing-source",
        "duplicate-source",
    ] {
        assert!(got.contains(code), "{code} in {:?}", codes(&f));
    }
    assert_eq!(
        f.iter().filter(|f| f.code == "missing-file").count(),
        2,
        "templated paths are skipped: {:?}",
        codes(&f)
    );
}

#[test]
fn dotenv_lines_are_checked() {
    let mut out = Vec::new();
    check_dotenv(
        ".hurl/.env",
        "ok=1\nno equals\n1bad=2\nq=\"open\nok=2\n  spaced = 3\n",
        &mut out,
    );
    let got: Vec<(&str, u32, u32)> = out.iter().map(|f| (f.code, f.line, f.column)).collect();
    assert_eq!(
        got,
        vec![
            ("env-syntax", 1, 0),
            ("env-name", 2, 0),
            ("env-quote", 3, 0),
            ("env-duplicate", 4, 0)
        ]
    );
}

#[test]
fn a_profile_env_file_without_a_profile_is_noted() {
    let dir = project(&[
        (".hurl/settings.json", r#"{ "profiles": { "dev": {} } }"#),
        (".hurl/.env.staging", "host=x\n"),
        (".hurl/.env.dev.local", "host=y\n"),
        (".hurl/.env.local", "host=z\n"),
        (".hurl/.env.cache", "token=a\n"),
        (".hurl/.env.cache.old", "token=b\n"),
    ]);
    assert_eq!(
        codes(&check_project(dir.path())),
        vec![(".hurl/.env.staging".into(), "unknown-profile", 0)]
    );
}

#[test]
fn schema_files_lock_registry_and_operations_are_checked() {
    let dir = project(&[
        (
            ".hurl/sync.lock",
            r#"{ "version": 1, "files": { ".hurl/generated/a.hurl": { "source": "s", "operation": "a", "hash": "md5:1" } } }"#,
        ),
        (
            ".hurl/schemas/schemas.json",
            r#"{ "$defs": { "users": { "$ref": "request/users.schema.json" }, "gone": { "$ref": "request/gone.schema.json" } } }"#,
        ),
        (
            ".hurl/schemas/request/users.schema.json",
            r#"{ "type": "object", "x-url": "**/users", "x-method": "post" }"#,
        ),
        (
            ".hurl/schemas/request/people.schema.json",
            r#"{ "type": "object", "x-url": "**/users", "x-method": "POST" }"#,
        ),
        (
            ".hurl/schemas/request/broken.schema.json",
            r#"{ "type": "objekt" }"#,
        ),
        (
            ".hurl/schemas/operations.json",
            r#"{ "version": 1, "sources": [], "operations": [ { "id": "a", "source": "s", "method": "GET", "path": "/a", "file": ".hurl/generated/a.hurl", "responses": { "200": { "schema": "generated/s.a.200.schema.json" } } } ] }"#,
        ),
    ]);
    let f = check_project(dir.path());
    let has = |file: &str, code: &str| f.iter().any(|x| x.file == file && x.code == code);
    assert!(has(".hurl/sync.lock", "schema"), "{:?}", codes(&f));
    assert!(
        has(".hurl/schemas/schemas.json", "missing-file"),
        "{:?}",
        codes(&f)
    );
    assert!(
        has(".hurl/schemas/request/users.schema.json", "schema"),
        "lower-case x-method: {:?}",
        codes(&f)
    );
    assert!(
        has(".hurl/schemas/request/broken.schema.json", "schema")
            || has(".hurl/schemas/request/broken.schema.json", "invalid-schema"),
        "{:?}",
        codes(&f)
    );
    assert!(
        f.iter().any(|x| x.code == "ambiguous-schema"),
        "{:?}",
        codes(&f)
    );
    assert!(
        has(".hurl/schemas/operations.json", "missing-file")
            || has(".hurl/schemas/operations.json", "schema"),
        "{:?}",
        codes(&f)
    );
}

#[test]
fn projects_are_found_below_the_root() {
    let dir = project(&[
        ("api/.hurl/settings.json", "{ \"bogus\": 1 }"),
        ("node_modules/x/.hurl/settings.json", "{ \"bogus\": 1 }"),
    ]);
    let f = check_tree(dir.path());
    assert_eq!(
        codes(&f),
        vec![("api/.hurl/settings.json".into(), "schema", 0)]
    );
}

/// The projects in this repository (examples, test workspaces) are valid.
#[test]
fn the_repository_samples_pass() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).parent().unwrap();
    let mut checked = 0;
    for dir in [
        "examples",
        "editors/vscode/src/itest",
        "editors/vscode/examples",
        "test",
        "tests",
    ] {
        let root = repo.join(dir);
        if !root.is_dir() {
            continue;
        }
        let projects = projects(&root);
        checked += projects.len();
        let errors: Vec<_> = check_tree(&root)
            .into_iter()
            .filter(|f| f.severity == Severity::Error)
            .collect();
        assert!(errors.is_empty(), "{dir}: {errors:#?}");
    }
    assert!(checked > 0, "found sample projects");
}

#[test]
fn dotenv_names_of_hurl_functions_are_refused() {
    let mut out = Vec::new();
    check_dotenv(".hurl/.env", "newUuid=1\nok=2\n", &mut out);
    let got: Vec<(&str, u32)> = out.iter().map(|f| (f.code, f.line)).collect();
    assert_eq!(got, vec![("env-reserved", 0)]);
}

#[test]
fn request_files_that_do_not_parse_are_errors() {
    let dir = project(&[
        ("ok.hurl", "GET http://x\nHTTP 200\n"),
        (
            "api/bad.hurl",
            "GET http://x\nHTTP 200\n[Asserts]\njsonpath \"$.a\" equalz 1\n",
        ),
        (".hurl/history/x.hurl", "not hurl"),
        ("node_modules/pkg/y.hurl", "not hurl"),
        ("nested/.hurl/settings.json", "{}"),
        ("nested/z.hurl", "not hurl"),
    ]);
    let found = check_project(dir.path());
    assert_eq!(
        codes(&found),
        vec![("api/bad.hurl".to_string(), SYNTAX_CODE, 3)],
        "{found:?}"
    );
    assert_eq!(found[0].severity, Severity::Error);
    assert_eq!(found[0].column, 15, "{found:?}");
}
