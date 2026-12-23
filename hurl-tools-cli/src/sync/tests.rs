//! The phase A gate: re-syncing three real-world-shaped descriptions (OpenAPI 3.0 YAML,
//! Swagger 2.0, OpenAPI 3.1) keeps every hand edit, updates what sync owns and reports
//! what it cannot decide.

use super::*;

const SPECS: [&str; 3] = [
    "petstore-3.0.yaml",
    "store-swagger-2.0.json",
    "todos-3.1.json",
];

fn spec_path(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/specs")
        .join(name)
}

fn project(spec: &str) -> (tempfile::TempDir, Vec<Source>) {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join(".hurl")).unwrap();
    fs::copy(spec_path(spec), dir.path().join(spec)).unwrap();
    let source = Source {
        name: name_from(spec),
        from: Some(spec.to_string()),
        command: None,
        output: None,
        host_variable: None,
        headers: None,
        new: false,
    };
    (dir, vec![source])
}

fn actions(plan: &Plan) -> BTreeMap<String, Action> {
    plan.changes
        .iter()
        .filter(|c| c.operation.is_some())
        .map(|c| (c.operation.clone().unwrap(), c.action))
        .collect()
}

/// Every path's first method, in order, as (path, method).
fn first_methods(doc: &Value) -> Vec<(String, String)> {
    doc["paths"]
        .as_object()
        .unwrap()
        .iter()
        .filter_map(|(p, item)| {
            item.as_object()?
                .keys()
                .find(|k| ["get", "put", "post", "delete", "patch"].contains(&k.as_str()))
                .map(|m| (p.clone(), m.clone()))
        })
        .collect()
}

#[test]
fn resync_keeps_hand_edits_for_every_spec() {
    for spec in SPECS {
        let (dir, sources) = project(spec);
        let root = dir.path();

        // First sync writes every request and the files sync owns.
        let first = plan(root, &sources);
        assert!(first.errors.is_empty(), "{spec}: {:?}", first.errors);
        assert!(
            actions(&first).values().all(|a| *a == Action::Create),
            "{spec}: {:?}",
            actions(&first)
        );
        apply(root, &first).unwrap();
        assert!(root.join(OPERATIONS).exists() && root.join(LOCK).exists());
        let ops: Value =
            serde_json::from_str(&fs::read_to_string(root.join(OPERATIONS)).unwrap()).unwrap();
        assert_eq!(
            ops["operations"].as_array().unwrap().len(),
            first
                .changes
                .iter()
                .filter(|c| c.operation.is_some())
                .count()
        );

        // Nothing changed: a second sync is a no-op and --check passes.
        let again = plan(root, &sources);
        assert!(
            !again.drifted(),
            "{spec}: {:?}",
            again
                .changes
                .iter()
                .filter(|c| c.action != Action::Unchanged)
                .collect::<Vec<_>>()
        );

        // A hand edit to the first request.
        let edited = first
            .changes
            .iter()
            .find(|c| c.operation.is_some())
            .unwrap()
            .path
            .clone();
        let mine = format!(
            "{}# my own assert\n",
            fs::read_to_string(root.join(&edited)).unwrap()
        );
        fs::write(root.join(&edited), &mine).unwrap();
        let after_edit = plan(root, &sources);
        assert!(!after_edit.drifted(), "{spec}: an edit alone is not drift");
        assert!(actions(&after_edit).values().any(|a| *a == Action::Edited));

        // The description changes: every operation (the edited one included) changes, the last
        // path disappears and a new operation appears.
        let mut doc = spec::parse(&fs::read_to_string(root.join(spec)).unwrap()).unwrap();
        let firsts = first_methods(&doc);
        for item in doc["paths"].as_object_mut().unwrap().values_mut() {
            for (m, op) in item.as_object_mut().unwrap() {
                if m != "parameters" {
                    op["summary"] = json!("Changed upstream");
                }
            }
        }
        let (gone, _) = firsts.last().unwrap().clone();
        doc["paths"].as_object_mut().unwrap().remove(&gone);
        doc["paths"]["/health"] = json!({ "get": { "operationId": "health", "responses": { "200": { "description": "ok" } } } });
        fs::write(root.join(spec), serde_json::to_string_pretty(&doc).unwrap()).unwrap();

        let changed = plan(root, &sources);
        assert!(changed.drifted(), "{spec}: --check fails on drift");
        let a = actions(&changed);
        assert_eq!(a.get("health"), Some(&Action::Create), "{spec}: {a:?}");
        assert!(
            a.values().any(|x| *x == Action::Conflict),
            "{spec}: edited + changed upstream is a conflict: {a:?}"
        );
        assert!(a.values().any(|x| *x == Action::Update), "{spec}: {a:?}");
        assert!(a.values().any(|x| *x == Action::Removed), "{spec}: {a:?}");
        apply(root, &changed).unwrap();

        // The hand edit survived; removed requests stay on disk.
        assert_eq!(
            fs::read_to_string(root.join(&edited)).unwrap(),
            mine,
            "{spec}: hand edit kept"
        );
        for c in changed
            .changes
            .iter()
            .filter(|c| c.action == Action::Removed)
        {
            assert!(root.join(&c.path).exists(), "{spec}: {} kept", c.path);
        }
        // The conflict stays visible until the user resolves it; the rest is in sync.
        let settled = plan(root, &sources);
        let left: Vec<_> = settled
            .changes
            .iter()
            .filter(|c| !matches!(c.action, Action::Unchanged | Action::Edited))
            .map(|c| (c.path.clone(), c.action))
            .collect();
        assert!(
            left.iter()
                .all(|(_, a)| matches!(a, Action::Conflict | Action::Removed)),
            "{spec}: {left:?}"
        );
        // Removed requests stay reported (and fail --check) until their file is deleted.
        let removed: Vec<String> = changed
            .changes
            .iter()
            .filter(|c| c.action == Action::Removed)
            .map(|c| c.path.clone())
            .collect();
        for p in &removed {
            assert!(
                left.iter().any(|(q, a)| q == p && *a == Action::Removed),
                "{spec}: {p} still reported after the sync: {left:?}"
            );
        }
        assert!(settled.drifted(), "{spec}: --check still fails");
        apply(root, &settled).unwrap();
        for p in &removed {
            fs::remove_file(root.join(p)).unwrap();
        }
        let cleaned = plan(root, &sources);
        assert!(
            !cleaned.changes.iter().any(|c| c.action == Action::Removed),
            "{spec}: deleting the file clears the report"
        );

        // "Keep mine" resolves the conflict until the operation changes again.
        let kept = plan_accepting(root, &sources, std::slice::from_ref(&edited), |_| false);
        assert_eq!(
            kept.changes
                .iter()
                .find(|c| c.path == edited)
                .unwrap()
                .action,
            Action::Edited
        );
        apply(root, &kept).unwrap();
        assert_eq!(
            plan(root, &sources)
                .changes
                .iter()
                .find(|c| c.path == edited)
                .unwrap()
                .action,
            Action::Edited,
            "{spec}"
        );
        assert_eq!(fs::read_to_string(root.join(&edited)).unwrap(), mine);
    }
}

#[test]
fn a_deleted_request_is_not_recreated() {
    let (dir, sources) = project(SPECS[0]);
    let root = dir.path();
    let first = plan(root, &sources);
    apply(root, &first).unwrap();
    let path = first
        .changes
        .iter()
        .find(|c| c.operation.is_some())
        .unwrap()
        .path
        .clone();
    fs::remove_file(root.join(&path)).unwrap();
    let again = plan(root, &sources);
    assert_eq!(
        again
            .changes
            .iter()
            .find(|c| c.path == path)
            .unwrap()
            .action,
        Action::Deleted
    );
    assert!(!again.drifted());
}

#[test]
fn a_broken_source_keeps_its_lock_and_schemas() {
    let (dir, mut sources) = project(SPECS[0]);
    let root = dir.path();
    apply(root, &plan(root, &sources)).unwrap();
    let schemas = fs::read_dir(root.join(SCHEMA_DIR)).unwrap().count();
    sources[0].from = Some("missing.yaml".into());
    let broken = plan(root, &sources);
    assert_eq!(broken.errors.len(), 1);
    assert!(
        !broken
            .changes
            .iter()
            .any(|c| matches!(c.action, Action::Removed | Action::Delete)),
        "{:?}",
        broken.changes
    );
    apply(root, &broken).unwrap();
    assert_eq!(
        fs::read_dir(root.join(SCHEMA_DIR)).unwrap().count(),
        schemas
    );
}

#[test]
fn settings_sources_and_names() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join(".hurl")).unwrap();
    fs::write(
        dir.path().join(".hurl/settings.json"),
        "{\n  // comment\n  \"variables\": { \"inline\": { \"host\": \"http://x\" } }\n}\n",
    )
    .unwrap();
    let source = Source {
        name: "petstore".into(),
        from: Some("https://x/openapi.json".into()),
        command: None,
        output: None,
        host_variable: None,
        headers: None,
        new: false,
    };
    add_source(dir.path(), &source).unwrap();
    assert_eq!(configured_sources(dir.path()).unwrap(), vec![source]);
    let text = fs::read_to_string(dir.path().join(".hurl/settings.json")).unwrap();
    assert!(text.contains("\"host\": \"http://x\""), "{text}");
    assert!(text.contains("// comment"), "{text}");
    assert_eq!(
        name_from("https://petstore3.swagger.io/api/v3/openapi.json"),
        "petstore3"
    );
    assert_eq!(
        name_from("https://raw.githubusercontent.com/stripe/openapi/master/openapi/spec3.json"),
        "stripe"
    );
    assert_eq!(
        name_from("https://raw.githubusercontent.com/kubernetes/kubernetes/master/api/openapi-spec/swagger.json"),
        "kubernetes"
    );
    assert_eq!(name_from("https://api.github.com/openapi.yaml"), "github");
    assert_eq!(name_from("openapi.json"), "api");
    assert_eq!(name_from("specs/github.yaml"), "github");
    assert_eq!(name_from("store-swagger-2.0.json"), "store-swagger-2-0");
}

#[test]
fn command_sources_read_stdout() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join(".hurl")).unwrap();
    fs::copy(spec_path(SPECS[2]), dir.path().join("spec.json")).unwrap();
    let cat = if cfg!(windows) {
        "type spec.json"
    } else {
        "cat spec.json"
    };
    let source = Source {
        name: "todos".into(),
        from: None,
        command: Some(cat.into()),
        output: Some("api".into()),
        host_variable: None,
        headers: None,
        new: false,
    };
    let p = plan(dir.path(), &[source]);
    assert!(p.errors.is_empty(), "{:?}", p.errors);
    assert!(
        p.changes
            .iter()
            .any(|c| c.path == "api/default/listTodos.hurl"),
        "{:?}",
        p.changes.iter().map(|c| &c.path).collect::<Vec<_>>()
    );
}

#[test]
fn generated_requests_parse_as_hurl() {
    for spec in SPECS {
        let (dir, sources) = project(spec);
        for c in plan(dir.path(), &sources)
            .changes
            .iter()
            .filter(|c| c.operation.is_some())
        {
            let text = c.content.as_deref().unwrap();
            if let Err(e) = hurl_core::parser::parse_hurl_file(text) {
                panic!("{spec} {}: {e:?}\n{text}", c.path);
            }
        }
    }
}

#[test]
fn url_sources_are_downloaded() {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let body = fs::read_to_string(spec_path(SPECS[2])).unwrap();
    let server = std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let mut buf = [0u8; 4096];
        let _ = s.read(&mut buf);
        let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
    });
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join(".hurl")).unwrap();
    let source = Source {
        name: "todos".into(),
        from: Some(format!("http://127.0.0.1:{port}/openapi.json")),
        command: None,
        output: None,
        host_variable: None,
        headers: None,
        new: false,
    };
    let p = plan(dir.path(), &[source]);
    server.join().unwrap();
    assert!(p.errors.is_empty(), "{:?}", p.errors);
    assert_eq!(
        p.changes
            .iter()
            .filter(|c| c.action == Action::Create)
            .count(),
        4
    );
}

#[test]
fn offline_skips_url_and_command_sources() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let spec = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/specs/todos-3.1.json");
    let local = Source {
        name: "todos".into(),
        from: Some(spec.to_string_lossy().into_owned()),
        command: None,
        output: None,
        host_variable: None,
        headers: None,
        new: false,
    };
    let remote = Source {
        name: "remote".into(),
        from: Some("http://127.0.0.1:1/openapi.json".into()),
        command: None,
        output: None,
        host_variable: None,
        headers: None,
        new: false,
    };
    let sources = vec![local, remote];
    let p = plan_accepting(root, &sources, &[], |s| !s.is_local());
    assert!(p.errors.is_empty(), "{:?}", p.errors);
    assert!(p
        .changes
        .iter()
        .any(|c| c.source.as_deref() == Some("todos")));
    assert!(!p
        .changes
        .iter()
        .any(|c| c.source.as_deref() == Some("remote")));
    let online = plan_accepting(root, &sources, &[], |_| false);
    assert_eq!(online.errors.len(), 1);
}

#[test]
fn base_url_resolves_relative_servers_against_the_description_url() {
    let doc = |servers: Value| json!({ "openapi": "3.0.0", "servers": servers });
    let from = Some("https://petstore3.swagger.io/api/v3/openapi.json");
    assert_eq!(
        base_url(&doc(json!([{ "url": "/api/v3" }])), from).as_deref(),
        Some("https://petstore3.swagger.io/api/v3")
    );
    assert_eq!(
        base_url(&doc(json!([{ "url": "v2/" }])), from).as_deref(),
        Some("https://petstore3.swagger.io/api/v3/v2")
    );
    assert_eq!(
        base_url(&doc(json!([{ "url": "//api.example.com/x" }])), from).as_deref(),
        Some("https://api.example.com/x")
    );
    assert_eq!(
        base_url(&doc(json!([])), from).as_deref(),
        Some("https://petstore3.swagger.io")
    );
    assert_eq!(
        base_url(
            &doc(json!([{ "url": "https://{region}.example.com/{v}", "variables": { "region": { "default": "eu" }, "v": { "default": "v1" } } }])),
            from
        )
        .as_deref(),
        Some("https://eu.example.com/v1")
    );
    // A local file can't resolve a relative server: it is kept as written.
    assert_eq!(
        base_url(&doc(json!([{ "url": "/api" }])), Some("openapi.json")).as_deref(),
        Some("/api")
    );
}

#[test]
fn header_variables_come_from_secrets_then_dotenv() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join(".hurl")).unwrap();
    fs::write(dir.path().join(".hurl/.env"), "spec_user=ada\n").unwrap();
    std::env::set_var("HURL_SECRET_sync_test_token", "s3cret");
    assert_eq!(
        expand(dir.path(), "Bearer {{ sync_test_token }} for {{spec_user}}").unwrap(),
        "Bearer s3cret for ada"
    );
    let err = expand(dir.path(), "{{nope_not_set}}")
        .unwrap_err()
        .to_string();
    assert!(err.contains("{{nope_not_set}} is not set"), "{err}");
}

/// Serves `body` to one request that carries `want_header`; else answers 401.
fn serve_once(body: String, want_header: &'static str) -> (String, std::thread::JoinHandle<()>) {
    use std::io::{Read, Write};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!(
        "http://{}/specs/openapi.json",
        listener.local_addr().unwrap()
    );
    let handle = std::thread::spawn(move || {
        let (mut s, _) = listener.accept().unwrap();
        let mut buf = vec![0u8; 8192];
        let n = s.read(&mut buf).unwrap();
        let req = String::from_utf8_lossy(&buf[..n]).to_lowercase();
        let reply = if req.contains(&want_header.to_lowercase()) {
            format!("HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len())
        } else {
            "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                .to_string()
        };
        s.write_all(reply.as_bytes()).unwrap();
    });
    (url, handle)
}

#[test]
fn a_url_source_sends_its_headers_and_records_the_resolved_server() {
    let spec = json!({
        "openapi": "3.0.3", "info": { "title": "t", "version": "1" },
        "servers": [{ "url": "/api/v3" }],
        "paths": { "/pets": { "get": { "operationId": "listPets", "responses": { "200": { "description": "ok" } } } } }
    })
    .to_string();
    let (url, server) = serve_once(spec, "authorization: bearer abc");
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join(".hurl")).unwrap();
    fs::write(dir.path().join(".hurl/.env.local"), "spec_token=abc\n").unwrap();
    let source = Source {
        name: "pets".into(),
        from: Some(url.clone()),
        command: None,
        output: None,
        host_variable: None,
        headers: Some(BTreeMap::from([(
            "Authorization".to_string(),
            "Bearer {{spec_token}}".to_string(),
        )])),
        new: true,
    };
    let plan = plan(dir.path(), std::slice::from_ref(&source));
    server.join().unwrap();
    assert!(plan.errors.is_empty(), "{:?}", plan.errors);
    let ops = plan
        .changes
        .iter()
        .find(|c| c.path == OPERATIONS)
        .and_then(|c| c.content.clone())
        .unwrap();
    let origin = url.trim_end_matches("/specs/openapi.json");
    assert!(
        ops.contains(&format!("\"server\": \"{origin}/api/v3\"")),
        "{ops}"
    );
    // After applying, a terminal sync seeds the host once and never overwrites it.
    apply(dir.path(), &plan).unwrap();
    seed_hosts(dir.path(), std::slice::from_ref(&source), &None);
    let env = fs::read_to_string(dir.path().join(".hurl/.env")).unwrap();
    assert_eq!(env, format!("host={origin}/api/v3\n"));
    seed_hosts(dir.path(), &[source], &None);
    assert_eq!(
        fs::read_to_string(dir.path().join(".hurl/.env")).unwrap(),
        env
    );
}

#[test]
fn check_exits_2_when_a_description_cannot_be_read() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join(".hurl")).unwrap();
    // A port nothing listens on.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let code = run(Options {
        root: Some(dir.path().to_path_buf()),
        from: Some(format!("http://127.0.0.1:{port}/openapi.json")),
        name: Some("down".into()),
        save: false,
        check: true,
        dry_run: false,
        json: true,
        offline: false,
        accept: vec![],
        headers: vec![],
    })
    .unwrap();
    assert_eq!(code, 2);
}

#[test]
fn check_passes_for_a_project_without_sources() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join(".hurl")).unwrap();
    let opts = |check| Options {
        root: Some(dir.path().to_path_buf()),
        from: None,
        name: None,
        save: false,
        check,
        dry_run: false,
        json: false,
        offline: false,
        accept: vec![],
        headers: vec![],
    };
    assert_eq!(run(opts(true)).unwrap(), 0);
    assert!(
        run(opts(false)).is_err(),
        "a plain sync still says what to add"
    );
}

fn new_source(name: &str, from: &str) -> Source {
    Source {
        name: name.into(),
        from: Some(from.into()),
        command: None,
        output: None,
        host_variable: None,
        headers: None,
        new: true,
    }
}

#[test]
fn a_new_api_gets_its_own_host_variable_when_host_is_taken() {
    let (dir, _) = project("petstore-3.0.yaml");
    let source = new_source("pets", "petstore-3.0.yaml");
    // Free: the new API takes `host`.
    let free = plan(dir.path(), std::slice::from_ref(&source));
    assert_eq!(free.sources[0]["hostVariable"], "host");
    // Taken by the project's own requests: `pets_host`, in requests and the plan.
    fs::write(dir.path().join(".hurl/.env"), "host=https://httpbin.org\n").unwrap();
    let taken = plan(dir.path(), std::slice::from_ref(&source));
    assert_eq!(taken.sources[0]["hostVariable"], "pets_host");
    let request = taken
        .changes
        .iter()
        .find(|c| c.operation.is_some())
        .and_then(|c| c.content.clone())
        .unwrap();
    assert!(request.contains("{{pets_host}}/"), "{request}");
    // An existing source keeps `host`, as before.
    let mut old = source.clone();
    old.new = false;
    assert_eq!(plan(dir.path(), &[old]).sources[0]["hostVariable"], "host");
    // Taken by another configured source.
    fs::remove_file(dir.path().join(".hurl/.env")).unwrap();
    let mut other = new_source("other", "petstore-3.0.yaml");
    other.new = false;
    let both = plan_accepting(dir.path(), &[other, source], &[], |s| s.name == "other");
    assert_eq!(both.sources[0]["hostVariable"], "pets_host");
}

#[test]
fn a_description_on_a_file_host_has_no_server_and_says_so() {
    let doc = json!({ "openapi": "3.0.0", "servers": [{ "url": "/v1.57" }] });
    let raw = "https://raw.githubusercontent.com/moby/moby/master/api/swagger.yaml";
    assert_eq!(base_url(&doc, Some(raw)), None);
    assert_eq!(base_url(&json!({ "openapi": "3.0.0" }), Some(raw)), None);
    // Absolute servers are kept wherever the description lives.
    let abs = json!({ "openapi": "3.0.0", "servers": [{ "url": "https://api.example.com" }] });
    assert_eq!(
        base_url(&abs, Some(raw)).as_deref(),
        Some("https://api.example.com")
    );
}

#[test]
fn a_host_variable_named_only_by_a_source_still_gets_its_value() {
    // A source's own "hostVariable" mentions the name: that is not a value for it.
    let dir = tempfile::tempdir().unwrap();
    let project = dir.path().join("api");
    fs::create_dir_all(dir.path().join(".git")).unwrap();
    fs::create_dir_all(dir.path().join(".hurl")).unwrap();
    fs::create_dir_all(project.join(".hurl")).unwrap();
    let with = |settings: &str| {
        fs::write(project.join(".hurl/settings.json"), settings).unwrap();
        super::defined(&project, "crates_host")
    };
    let named = r#"{"sync": {"sources": [{"name": "crates", "hostVariable": "crates_host"}]}}"#;
    assert_eq!(with(named), None);
    let inline = r#"{"variables": {"inline": {"crates_host": "https://x"}}}"#;
    assert_eq!(with(inline).as_deref(), Some("https://x"));
    let dev = r#"{"profiles": {"dev": {"variables": {"crates_host": "http://localhost"}}}}"#;
    assert_eq!(with(dev).as_deref(), Some(""));
    // The workspace's value counts too: a run uses it.
    fs::write(dir.path().join(".hurl/.env"), "crates_host=https://ws\n").unwrap();
    assert_eq!(with(named).as_deref(), Some("https://ws"));
}

/// Names that Hurl or a file system doesn't take as they are.
#[test]
fn odd_names_still_give_one_request_each_that_hurl_reads() {
    let dir = tempfile::tempdir().unwrap();
    fs::create_dir_all(dir.path().join(".hurl")).unwrap();
    let ok = json!({ "200": { "description": "ok" } });
    let form = json!({ "multipart/form-data": { "schema": { "type": "object", "properties": {
        "my file": { "type": "string", "format": "binary" }, "a,b": { "type": "string" }
    } } } });
    let header = json!({ "name": "X-\"H", "in": "header", "required": true, "schema": { "type": "string" } });
    let doc = json!({
        "openapi": "3.0.3", "info": { "title": "t", "version": "1" },
        "paths": {
            "/a": { "get": { "operationId": "same", "responses": ok } },
            "/b": { "get": { "operationId": "Same", "responses": ok } },
            "/c": { "get": { "operationId": "same", "responses": ok } },
            "/d": { "get": { "operationId": "x/y", "responses": ok } },
            "/e": { "get": { "operationId": "x:y", "responses": ok } },
            "/f": { "post": { "tags": ["con"], "requestBody": { "content": form }, "parameters": [header], "responses": ok } }
        }
    });
    fs::write(dir.path().join("api.json"), doc.to_string()).unwrap();
    let (_, mut sources) = project(SPECS[0]);
    sources[0].from = Some("api.json".into());
    let first = plan(dir.path(), &sources);
    apply(dir.path(), &first).unwrap();
    let requests: Vec<&str> = first
        .changes
        .iter()
        .filter(|c| c.operation.is_some())
        .map(|c| c.path.as_str())
        .collect();
    let unique: BTreeSet<String> = requests.iter().map(|p| p.to_lowercase()).collect();
    assert_eq!((requests.len(), unique.len()), (6, 6), "{requests:?}");
    assert!(
        requests.iter().any(|p| p.contains("/_con/")),
        "{requests:?}"
    );
    for path in requests {
        let text = fs::read_to_string(dir.path().join(path)).unwrap();
        hurl_core::parser::parse_hurl_file(&text).unwrap_or_else(|e| panic!("{text}\n{e:?}"));
    }
    assert!(!plan(dir.path(), &sources).drifted());
}
