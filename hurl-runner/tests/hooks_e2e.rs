//! Hooks end to end: a local HTTP server, a file with hooks, and the report they leave.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;

use hurl_runner::hooks::{self, ScriptedRun};
use hurl_script::ScriptHost;
use serde_json::{json, Value};

/// Answers every request with JSON describing it, and sets a cookie on /login.
fn echo_server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            reader.read_line(&mut line).unwrap();
            let target = line.split_whitespace().nth(1).unwrap_or("/").to_string();
            let mut headers = serde_json::Map::new();
            let mut len = 0;
            loop {
                let mut h = String::new();
                reader.read_line(&mut h).unwrap();
                let h = h.trim_end();
                if h.is_empty() {
                    break;
                }
                if let Some((k, v)) = h.split_once(':') {
                    if k.eq_ignore_ascii_case("content-length") {
                        len = v.trim().parse().unwrap_or(0);
                    }
                    headers.insert(k.to_ascii_lowercase(), Value::String(v.trim().into()));
                }
            }
            let mut body = vec![0; len];
            reader.read_exact(&mut body).unwrap();
            let out = json!({"target": target, "headers": headers, "body": String::from_utf8_lossy(&body)}).to_string();
            let cookie = if target.starts_with("/login") {
                "Set-Cookie: sid=abc; Path=/\r\n"
            } else {
                ""
            };
            let code: u16 = target
                .strip_prefix("/status/")
                .and_then(|c| c.parse().ok())
                .unwrap_or(200);
            let mut s = stream;
            write!(s, "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\n{cookie}Content-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len()).unwrap();
        }
    });
    format!("http://{addr}")
}

/// `run.parallel` in settings: Hurl's workers would read the file from disk, without what
/// the hook changed.
#[test]
fn a_header_only_edit_is_sent_with_parallel_on() {
    let host = echo_server();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join(".hurl/scripts")).unwrap();
    std::fs::write(
        root.join(".hurl/scripts/env.js"),
        r#"request.headers.set("X-Env", "from-hook");"#,
    )
    .unwrap();
    let file = root.join("api.hurl");
    let content = "# @before env.js\nGET {{host}}/echo\nX-Key: 1\nHTTP 200\n[Asserts]\njsonpath \"$.headers['x-env']\" == \"from-hook\"\n";
    std::fs::write(&file, content).unwrap();
    let report_dir = root.join("report");
    std::fs::create_dir_all(&report_dir).unwrap();
    let run = ScriptedRun {
        base_args: vec![
            "--jobs".into(),
            "4".into(),
            "--parallel".into(),
            "--variable".into(),
            format!("host={host}"),
        ],
        report_dir,
        host: ScriptHost::new(root.join(".hurl/scripts")),
        vars: BTreeMap::from([("host".to_string(), json!(host))]),
        sources: BTreeMap::new(),
        secrets: BTreeMap::new(),
        profile: None,
        from_entry: None,
        to_entry: None,
        quiet: true,
        isolated: false,
        scripts: Default::default(),
        call_path: String::new(),
        depth: 0,
        auth: None,
        passed: Default::default(),
    };
    let entries = hooks::entry_hooks(content, &Default::default()).unwrap();
    let mut runner = hooks::EntryRunner::new(run, &file, entries);
    let out = runner.run_entry(1, true).unwrap();
    assert_eq!(out.exit_code, 0, "{:?}", out.failures);
}

#[test]
fn hooks_change_requests_share_cookies_and_record_every_test() {
    let host = echo_server();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join(".hurl/scripts")).unwrap();
    std::fs::write(
        root.join(".hurl/scripts/sign.js"),
        r#"export function before({ request, project, vars, cookies }) {
            request.headers.set("X-Sig", "sig:" + project.variables.who);
            request.headers.delete("X-Old");
            request.query.set("page", 2);
            request.body.set({ signed: true });
            vars.persist("saved", "yes", { local: true });
            vars.set("sid_before", cookies.get("sid") ?? "none");
        }"#,
    )
    .unwrap();
    std::fs::write(
        root.join(".hurl/scripts/check.js"),
        r#"export async function after({ response, test, expect, cookies, vars }) {
            const b = response.json();
            await test("signed", () => expect(b.headers["x-sig"]).toBe("sig:ada"));
            await test("old header gone", () => expect(b.headers["x-old"]).toBeFalsy());
            await test("page added", () => expect(b.target).toContain("page=2"));
            await test("body replaced", () => expect(JSON.parse(b.body)).toEqual({ signed: true }));
            await test("cookie sent", () => expect(b.headers["cookie"]).toContain("sid=abc"));
            await test("fails on purpose", () => expect(response.status).toBe(201));
            vars.set("jar", cookies.get("sid"));
        }"#,
    )
    .unwrap();
    let file = root.join("api.hurl");
    std::fs::write(
        &file,
        "GET {{host}}/login\nHTTP 200\n\n# @before sign.js\n# @after check.js\nPOST {{host}}/echo?q=1\nX-Old: 1\n{\"orig\": true}\nHTTP 200\n[Asserts]\njsonpath \"$.target\" startsWith \"/echo\"\n",
    )
    .unwrap();
    let content = std::fs::read_to_string(&file).unwrap();
    let entries = hooks::entry_hooks(&content, &Default::default()).unwrap();
    let report_dir = root.join("report");
    std::fs::create_dir_all(&report_dir).unwrap();
    let vars = BTreeMap::from([
        ("host".to_string(), json!(host)),
        ("who".to_string(), json!("ada")),
    ]);
    let run = ScriptedRun {
        base_args: vec![
            "--variable".into(),
            format!("host={host}"),
            "--variable".into(),
            "who=ada".into(),
        ],
        report_dir: report_dir.clone(),
        host: ScriptHost::new(root.join(".hurl/scripts")),
        vars,
        sources: BTreeMap::from([("who".to_string(), ".hurl/.env".to_string())]),
        secrets: BTreeMap::new(),
        profile: None,
        from_entry: None,
        to_entry: None,
        quiet: true,
        isolated: false,
        scripts: Default::default(),
        call_path: String::new(),
        depth: 0,
        auth: None,
        passed: Default::default(),
    };
    let mut runner = hooks::EntryRunner::new(run, &file, entries);
    let first = runner.run_entry(1, false).unwrap();
    assert_eq!(first.exit_code, 0);
    let second = runner.run_entry(2, true).unwrap();
    assert_eq!(second.exit_code, 4, "{:?}", second.failures);
    let passed: Vec<_> = second
        .checks
        .iter()
        .filter(|c| c.passed)
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(
        passed,
        [
            "signed",
            "old header gone",
            "page added",
            "body replaced",
            "cookie sent"
        ]
    );
    assert_eq!(second.failures.len(), 1);
    assert_eq!(runner.variables()["jar"], json!("abc"));
    assert_eq!(runner.variables()["sid_before"], json!("abc"));
    runner.finish().unwrap();

    let env_local = std::fs::read_to_string(root.join(".hurl/.env.local")).unwrap();
    assert_eq!(env_local, "saved=yes\n");
    // The report points at the real file and its lines, with every hook test as an assert.
    let report: Value =
        serde_json::from_str(&std::fs::read_to_string(report_dir.join("report.json")).unwrap())
            .unwrap();
    let file_report = report.as_array().unwrap().last().unwrap();
    assert_eq!(file_report["filename"], json!(file.display().to_string()));
    let asserts = file_report["entries"][1]["asserts"].as_array().unwrap();
    assert!(asserts
        .iter()
        .any(|a| a["line"] == json!(11) && a["success"] == json!(true)));
    let tests: Vec<_> = asserts.iter().filter(|a| a.get("test").is_some()).collect();
    assert_eq!(tests.len(), 6);
    assert!(tests.iter().all(|a| a["line"] == json!(5)));
}

/// A project folder with scripts, and a runner for one of its files.
struct Project {
    _tmp: tempfile::TempDir,
    root: std::path::PathBuf,
    host: String,
}

impl Project {
    fn new(scripts: &[(&str, &str)], files: &[(&str, &str)]) -> Self {
        let host = echo_server();
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().to_path_buf();
        std::fs::create_dir_all(root.join(".hurl/scripts")).unwrap();
        for (name, text) in scripts {
            std::fs::write(root.join(".hurl/scripts").join(name), text).unwrap();
        }
        for (name, text) in files {
            let path = root.join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        Self {
            _tmp: tmp,
            root,
            host,
        }
    }

    fn runner(&self, name: &str, scripts: hooks::ScriptsConfig) -> hooks::EntryRunner {
        self.runner_with(name, scripts, &[])
    }

    fn runner_with(
        &self,
        name: &str,
        scripts: hooks::ScriptsConfig,
        extra: &[(&str, &str)],
    ) -> hooks::EntryRunner {
        let file = self.root.join(name);
        let content = std::fs::read_to_string(&file).unwrap();
        let entries = hooks::entry_hooks(&content, &scripts).unwrap();
        let report_dir = self.root.join("report");
        std::fs::create_dir_all(&report_dir).unwrap();
        let run = ScriptedRun {
            base_args: std::iter::once(("host", self.host.as_str()))
                .chain(extra.iter().copied())
                .flat_map(|(k, v)| ["--variable".to_string(), format!("{k}={v}")])
                .collect(),
            report_dir,
            host: ScriptHost::new(self.root.join(".hurl/scripts")),
            vars: BTreeMap::from([("host".to_string(), json!(self.host))]),
            sources: BTreeMap::new(),
            secrets: BTreeMap::new(),
            profile: None,
            from_entry: None,
            to_entry: None,
            quiet: true,
            isolated: false,
            scripts,
            call_path: String::new(),
            depth: 0,
            auth: None,
            passed: Default::default(),
        };
        hooks::EntryRunner::new(run, &file, entries)
    }
}

#[test]
fn hooks_run_other_files_and_loop_over_their_results() {
    let p = Project::new(
        &[(
            "loop.js",
            r#"export async function after({ hurl, vars, test, expect }) {
                const seen = [];
                for (const id of [1, 2, 3]) {
                    const r = hurl.run("items/get.hurl", { vars: { id }, key: id });
                    seen.push(r.captures.target);
                    await test(`item ${id}`, () => expect(r.passed).toBe(true));
                }
                vars.set("seen", seen.join(","));
                const login = hurl.run("../login.hurl");
                vars.set("steps", login.steps.length);
            }"#,
        )],
        &[
            (
                "suite/main.hurl",
                "# @after loop.js\nGET {{host}}/start\nHTTP 200\n",
            ),
            (
                "suite/items/get.hurl",
                "GET {{host}}/items/{{id}}\nHTTP 200\n[Captures]\ntarget: jsonpath \"$.target\"\n",
            ),
            (
                "login.hurl",
                "# @name login\nGET {{host}}/login\nHTTP 200\n",
            ),
        ],
    );
    let mut runner = p.runner("suite/main.hurl", Default::default());
    let out = runner.run_entry(1, true).unwrap();
    assert_eq!(out.exit_code, 0, "{:?}", out.failures);
    assert_eq!(
        runner.variables()["seen"],
        json!("/items/1,/items/2,/items/3")
    );
    assert_eq!(runner.variables()["steps"], json!(1));
    assert_eq!(out.checks.iter().filter(|c| c.passed).count(), 3);
    runner.finish().unwrap();
    // Every nested request has its run-time path in the trace.
    let paths: Vec<String> = hurl_runner::trace::events()
        .into_iter()
        .filter(|e| e.kind == "step.end")
        .map(|e| e.path)
        .collect();
    assert!(
        paths
            .iter()
            .any(|x| x.contains("main.hurl#1 > suite/items/get.hurl[2] > ")
                && x.ends_with("get.hurl#1")),
        "{paths:?}"
    );
}

#[test]
fn hurl_run_stays_inside_the_workspace() {
    let outside = tempfile::tempdir().unwrap();
    let elsewhere = outside.path().join("elsewhere.hurl");
    std::fs::write(&elsewhere, "GET {{host}}/elsewhere\nHTTP 200\n").unwrap();
    std::fs::write(outside.path().join("secret.txt"), "TOKEN=abc\n").unwrap();
    let call = |target: &str| {
        let script = format!(
            r#"export function before({{ hurl }}) {{ hurl.run({}); }}"#,
            serde_json::to_string(target).unwrap()
        );
        let p = Project::new(
            &[("call.js", script.as_str())],
            &[
                (
                    "main.hurl",
                    "# @before call.js\nGET {{host}}/main\nHTTP 200\n",
                ),
                ("inside.hurl", "GET {{host}}/inside\nHTTP 200\n"),
            ],
        );
        let mut runner = p.runner("main.hurl", hooks::ScriptsConfig::default());
        let out = runner.run_entry(1, true).unwrap();
        out.failures
            .iter()
            .map(|(_, m)| m.clone())
            .collect::<Vec<_>>()
            .join("\n")
    };
    assert_eq!(call("inside.hurl"), "", "a file in the project runs");
    let msg = call(elsewhere.to_str().unwrap());
    assert!(msg.contains("outside it"), "{msg}");
    let msg = call(outside.path().join("secret.txt").to_str().unwrap());
    assert!(msg.contains(".hurl files only"), "{msg}");
    assert!(
        !msg.contains("TOKEN"),
        "the file's text is not echoed: {msg}"
    );
}

#[test]
fn hurl_run_stops_at_the_depth_limit() {
    let p = Project::new(
        &[(
            "again.js",
            r#"export function before({ hurl }) {
                const r = hurl.run("self.hurl");
                if (r.failed) throw new Error(r.steps[0].failures[0].message);
            }"#,
        )],
        &[(
            "self.hurl",
            "# @before again.js\nGET {{host}}/self\nHTTP 200\n",
        )],
    );
    let scripts = hooks::ScriptsConfig {
        max_depth: Some(3),
        ..Default::default()
    };
    let mut runner = p.runner("self.hurl", scripts);
    let out = runner.run_entry(1, true).unwrap();
    assert_eq!(out.exit_code, 3);
    assert!(
        out.failures
            .iter()
            .any(|(_, m)| m.contains("nest deeper than 3")),
        "{:?}",
        out.failures
    );
}

#[test]
fn before_hooks_skip_requests_and_stop_the_file() {
    let p = Project::new(
        &[
            (
                "gate.js",
                r#"export function before({ skip, vars }) { if (vars.get("feature") !== "on") skip("feature off"); }"#,
            ),
            ("halt.js", r#"export function after({ hurl }) { hurl.stop("enough"); }"#),
        ],
        &[(
            "flow.hurl",
            "# @before gate.js\nGET {{host}}/feature\nHTTP 200\n\n# @after halt.js\nGET {{host}}/two\nHTTP 200\n\nGET {{host}}/three\nHTTP 200\n",
        )],
    );
    let mut runner = p.runner("flow.hurl", Default::default());
    let first = runner.run_entry(1, false).unwrap();
    assert_eq!(first.exit_code, 0);
    assert_eq!(first.skipped.as_deref(), Some("feature off"));
    assert!(first.response.is_none());
    assert!(!first.stops_file(false));
    let second = runner.run_entry(2, false).unwrap();
    assert_eq!(second.stop.as_deref(), Some("enough"));
    assert!(
        second.response.is_some(),
        "{} {:?}",
        second.exit_code,
        second.failures
    );
    assert!(second.stops_file(false));
    runner.finish().unwrap();
    let report: Value =
        serde_json::from_str(&std::fs::read_to_string(p.root.join("report/report.json")).unwrap())
            .unwrap();
    let file = report.as_array().unwrap().last().unwrap();
    assert_eq!(file["entries"][0]["skipped"], json!("feature off"));
    assert_eq!(file["entries"].as_array().unwrap().len(), 2);
}

#[test]
fn on_error_handlers_retry_skip_and_abort() {
    let p = Project::new(
        &[
            (
                "retry.js",
                r#"export function onError({ event }) {
                    if (event.kind !== "assertFailed" || event.status !== 503) return "continue";
                    return { action: "retry", vars: { code: 200 } };
                }"#,
            ),
            ("skip.js", r#"export function onError() { return { action: "skip", reason: "known outage" }; }"#),
            ("abort.js", r#"export function onError({ event }) { return { action: "abort", reason: `gave up at ${event.path}` }; }"#),
            ("always.js", r#"export function onError() { return "retry"; }"#),
        ],
        &[(
            "flaky.hurl",
            "# @onError retry.js\nGET {{host}}/status/{{code}}\nHTTP 200\n\n# @onError skip.js\nGET {{host}}/status/500\nHTTP 200\n\n# @onError always.js\nGET {{host}}/status/502\nHTTP 200\n\n# @onError abort.js\nGET {{host}}/status/404\nHTTP 200\n",
        )],
    );
    let mut runner = p.runner_with(
        "flaky.hurl",
        hooks::ScriptsConfig {
            max_retries: Some(2),
            ..Default::default()
        },
        &[("code", "503")],
    );
    let retried = runner.run_entry(1, false).unwrap();
    assert_eq!(retried.exit_code, 0, "{:?}", retried.failures);
    assert_eq!(retried.retries, 1);

    let skipped = runner.run_entry(2, false).unwrap();
    assert_eq!(skipped.exit_code, 0);
    assert_eq!(skipped.skipped.as_deref(), Some("known outage"));

    let gave_up = runner.run_entry(3, false).unwrap();
    assert_eq!(gave_up.retries, 2);
    assert_ne!(gave_up.exit_code, 0);
    assert!(gave_up
        .failures
        .iter()
        .any(|(_, m)| m.contains("gave up after 2 retries")));

    let aborted = runner.run_entry(4, false).unwrap();
    assert!(aborted.stop.as_deref().unwrap().starts_with("gave up at"));
    assert!(aborted.stops_file(false));
    runner.finish().unwrap();
    let report: Value =
        serde_json::from_str(&std::fs::read_to_string(p.root.join("report/report.json")).unwrap())
            .unwrap();
    // The retried attempt left no result of its own.
    let entries = report.as_array().unwrap().last().unwrap()["entries"]
        .as_array()
        .unwrap()
        .clone();
    assert_eq!(entries.len(), 4);
    assert_eq!(entries[0]["retries"], json!(1));
    assert_eq!(entries[2]["retries"], json!(2));
}

#[test]
fn hooks_see_the_workspace_level_and_projects_inherit_its_variables() {
    let p = Project::new(
        &[(
            "ws.js",
            r#"export function before({ workspace, project, vars }) {
                vars.set("seen", [workspace.variables.region, project.variables.region, project.scope, workspace.sources.region].join("|"));
            }"#,
        )],
        &[(
            "apis/pets/a.hurl",
            "# @before ws.js\nGET {{host}}/x\nHTTP 200\n",
        )],
    );
    // The project lives in apis/pets with its own .hurl; the workspace is p.root.
    std::fs::create_dir_all(p.root.join(".git")).unwrap();
    std::fs::write(p.root.join(".hurl/.env"), "region=eu\n").unwrap();
    std::fs::create_dir_all(p.root.join("apis/pets/.hurl/scripts")).unwrap();
    std::fs::copy(
        p.root.join(".hurl/scripts/ws.js"),
        p.root.join("apis/pets/.hurl/scripts/ws.js"),
    )
    .unwrap();
    let file = p.root.join("apis/pets/a.hurl");
    let content = std::fs::read_to_string(&file).unwrap();
    let entries = hooks::entry_hooks(&content, &Default::default()).unwrap();
    let report_dir = p.root.join("report");
    std::fs::create_dir_all(&report_dir).unwrap();
    let run = ScriptedRun {
        base_args: vec!["--variable".into(), format!("host={}", p.host)],
        report_dir,
        host: ScriptHost::new(p.root.join("apis/pets/.hurl/scripts")),
        vars: BTreeMap::from([
            ("host".to_string(), json!(p.host)),
            ("region".to_string(), json!("us")),
        ]),
        sources: BTreeMap::new(),
        secrets: BTreeMap::new(),
        profile: None,
        from_entry: None,
        to_entry: None,
        quiet: true,
        isolated: false,
        scripts: Default::default(),
        call_path: String::new(),
        depth: 0,
        auth: None,
        passed: Default::default(),
    };
    let mut runner = hooks::EntryRunner::new(run, &file, entries);
    let out = runner.run_entry(1, true).unwrap();
    assert_eq!(out.exit_code, 0, "{:?}", out.failures);
    assert_eq!(
        runner.variables()["seen"],
        json!("eu|us|apis/pets|../../.hurl/.env")
    );
}

/// Request by request (as the debugger runs them): auth on each request, except one with
/// `# @auth none` or its own Authorization header.
#[test]
fn each_request_gets_auth_unless_it_opts_out() {
    let host = echo_server();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let file = root.join("auth.hurl");
    let content = format!(
        "GET {host}/a\nHTTP 200\n[Asserts]\njsonpath \"$.headers.authorization\" == \"Bearer t0k\"\n\n# @auth none\nGET {host}/b\nHTTP 200\n[Asserts]\njsonpath \"$.headers.authorization\" not exists\n\nGET {host}/c\nAuthorization: mine\nHTTP 200\n[Asserts]\njsonpath \"$.headers.authorization\" == \"mine\"\n"
    );
    std::fs::write(&file, &content).unwrap();
    let entries = hooks::entry_hooks(&content, &Default::default()).unwrap();
    let report_dir = root.join("report");
    std::fs::create_dir_all(&report_dir).unwrap();
    let cfg =
        hurl_runner::auth::AuthConfig::from_value(&json!({"method": "bearer", "token": "t0k"}))
            .unwrap()
            .unwrap();
    let cx = hurl_runner::auth::AuthContext {
        resolver: Default::default(),
        cache_root: root.to_path_buf(),
        http: Default::default(),
        interaction: hurl_runner::auth::Interaction::Never,
        profile: None,
        force_refresh: false,
    };
    let applied = hurl_runner::auth::prepare(&cfg, &cx).unwrap();
    let run = ScriptedRun {
        base_args: vec![],
        report_dir,
        host: ScriptHost::new(root.join(".hurl/scripts")),
        vars: BTreeMap::new(),
        sources: BTreeMap::new(),
        secrets: applied.secrets.clone(),
        profile: None,
        from_entry: None,
        to_entry: None,
        quiet: true,
        isolated: false,
        scripts: Default::default(),
        call_path: String::new(),
        depth: 0,
        auth: Some(applied),
        passed: Default::default(),
    };
    let mut runner = hooks::EntryRunner::new(run, &file, entries);
    for i in 1..=3 {
        let out = runner.run_entry(i, i == 3).unwrap();
        assert_eq!(out.exit_code, 0, "request {i}: {:?}", out.failures);
    }
}

/// The command line holds back the error of an attempt an onError handler retried and
/// shows it as a retry; a request that still fails shows its last error as an error.
/// (Runs the binary: the test harness keeps its own copy of standard error.)
#[test]
fn retried_attempts_print_as_retries_not_errors() {
    let p = Project::new(
        &[
            (
                "retry.js",
                r#"if (event.status === 503 && event.canRetry) retry({ vars: { code: 200 } });"#,
            ),
            ("always.js", r#"if (event.canRetry) retry();"#),
        ],
        &[
            (
                "flaky.hurl",
                "# @onError retry.js\nGET {{host}}/status/{{code}}\nHTTP 200\n",
            ),
            (
                "down.hurl",
                "# @onError always.js\nGET {{host}}/status/502\nHTTP 200\n",
            ),
        ],
    );
    std::fs::write(
        p.root.join(".hurl/settings.json"),
        r#"{"scripts": {"maxRetries": 2}}"#,
    )
    .unwrap();
    let run = |file: &str| {
        std::process::Command::new(env!("CARGO_BIN_EXE_hurl-runner"))
            .current_dir(&p.root)
            .args([
                "--no-color",
                "--variable",
                &format!("host={}", p.host),
                "--variable",
                "code=503",
                file,
            ])
            .output()
            .unwrap()
    };
    let out = run("flaky.hurl");
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{err}");
    assert!(
        err.contains("retry: Assert status code (attempt 1, retried by retry.js)"),
        "{err}"
    );
    assert!(err.contains("passed after 1 retry"), "{err}");
    assert!(!err.contains("error:"), "{err}");

    let out = run("down.hurl");
    let err = String::from_utf8_lossy(&out.stderr);
    assert_ne!(out.status.code(), Some(0), "{err}");
    assert_eq!(err.matches("retry: Assert status code").count(), 2, "{err}");
    assert!(err.contains("(attempt 2, retried by always.js)"), "{err}");
    assert_eq!(err.matches("error: Assert status code").count(), 1, "{err}");
    assert!(err.contains("still failed after 2 retries"), "{err}");
}

/// A capture marked `redact`, and whatever contains it, reaches later requests, hooks and
/// called files with its real value, and nothing that is printed or saved has it.
#[test]
fn redacted_captures_are_sent_for_real_and_stay_out_of_what_is_saved() {
    let p = Project::new(
        &[
            (
                "check.js",
                r#"console.log("token is", vars.get("token"));
                vars.set("copy", vars.get("token") + "!");
                const again = hurl.run("again.hurl").captures.inner;
                vars.set("inner", again);
                console.log("inner is", again);"#,
            ),
            (
                "fail.js",
                r#"throw new Error("no luck with " + vars.get("token"));"#,
            ),
        ],
        &[
            (
                "api.hurl",
                r#"GET {{host}}/login
X-T: {{seed}}-one
HTTP 200
[Captures]
token: jsonpath "$.headers['x-t']" redact
sid: cookie "sid" redact
link: jsonpath "$.headers['x-t']" replace "seed" "/next?t=seed"

# @before check.js
GET {{host}}/a
A: {{token}}
B: {{link}}
C: {{copy}}
D: {{inner}}
HTTP 200
[Asserts]
jsonpath "$.headers.a" == "seed-one"
jsonpath "$.headers.b" == "/next?t=seed-one"
jsonpath "$.headers.c" == "seed-one!"
jsonpath "$.headers.d" == "seed-two"
jsonpath "$.headers.cookie" == "sid=abc"

# A new token takes the place of the old one, which stays redacted.
GET {{host}}/refresh
X-T: {{seed}}-three
HTTP 200
[Captures]
token: jsonpath "$.headers['x-t']" redact

GET {{host}}/b?old=seed-one
A: {{token}}
HTTP 200
[Asserts]
jsonpath "$.headers.a" == "seed-three"

# Captured without `redact`, it is a plain variable again.
GET {{host}}/public
X-T: plain
HTTP 200
[Captures]
token: jsonpath "$.headers['x-t']"

GET {{host}}/c
A: {{token}}
HTTP 200
[Asserts]
jsonpath "$.headers.a" == "plain"
"#,
            ),
            (
                "again.hurl",
                "GET {{host}}/login\nX-T: {{seed}}-two\nHTTP 200\n[Captures]\ninner: jsonpath \"$.headers['x-t']\" redact\n",
            ),
            (
                "fail.hurl",
                "GET {{host}}/login\nX-T: {{seed}}-four\nHTTP 200\n[Captures]\ntoken: jsonpath \"$.headers['x-t']\" redact\n\n# @after fail.js\nGET {{host}}/d\nA: {{token}}\nHTTP 200\n",
            ),
        ],
    );
    let secrets = ["seed-one", "seed-two", "seed-three", "seed-four"];
    let run = |file: &str| {
        let out = std::process::Command::new(env!("CARGO_BIN_EXE_hurl-runner"))
            .current_dir(&p.root)
            .args(["--no-color", "--cache-captures", "--trace", "trace.json"])
            .args(["--variable", &format!("host={}", p.host)])
            .args(["--variable", "seed=seed", file])
            .output()
            .unwrap();
        let text = format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        for secret in secrets {
            assert!(!text.contains(secret), "{secret} printed: {text}");
        }
        (out.status.code(), text)
    };
    let (code, text) = run("api.hurl");
    assert_eq!(code, Some(0), "{text}");
    assert!(text.contains("token is ***"), "{text}");
    assert!(text.contains("inner is ***"), "{text}");
    let env = std::fs::read_to_string(p.root.join(".hurl/.env.cache")).unwrap();
    assert!(env.contains("token=\"plain\"\n"), "{env}");
    assert!(!env.contains("***"), "{env}");
    let (code, text) = run("fail.hurl");
    assert_eq!(code, Some(4), "{text}");
    assert!(text.contains("no luck with ***"), "{text}");
    let env = std::fs::read_to_string(p.root.join(".hurl/.env.cache")).unwrap();
    assert!(!env.contains("token="), "{env}");

    // A file without hooks saves none of it either.
    let (code, text) = run("again.hurl");
    assert_eq!(code, Some(0), "{text}");

    let mut dirs = vec![p.root.join(".hurl")];
    let mut files = vec![p.root.join("trace.json")];
    while let Some(dir) = dirs.pop() {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            match e.path().is_dir() {
                true => dirs.push(e.path()),
                false => files.push(e.path()),
            }
        }
    }
    for file in files {
        let text = String::from_utf8_lossy(&std::fs::read(&file).unwrap()).into_owned();
        for secret in secrets {
            assert!(
                !text.contains(secret),
                "{secret} in {}: {text}",
                file.display()
            );
        }
    }
}

#[test]
fn the_run_log_says_what_put_each_part_in() {
    let host = echo_server();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let scripts = root.join(".hurl/scripts");
    std::fs::create_dir_all(scripts.join("lib")).unwrap();
    std::fs::write(
        scripts.join("lib/sign.js"),
        "export function sign(request) {\n  request.headers.set('X-Sig', 'k3y');\n}\n",
    )
    .unwrap();
    std::fs::write(
        scripts.join("order.js"),
        "import { sign } from './lib/sign.js';\nconst r = hurl.run('_login.hurl', { vars: { user: 'ada' }, key: 7 });\nvars.set('token', r.captures.token);\nsign(request);\nrequest.query.set('page', '2');\nrequest.headers.delete('X-Old');\nrequest.body.set('changed');\n",
    )
    .unwrap();
    std::fs::write(
        scripts.join("again.js"),
        "\nif (event.canRetry) retry({ vars: { code: 200 } });\n",
    )
    .unwrap();
    std::fs::write(
        root.join("_login.hurl"),
        "GET {{host}}/login?u={{user}}\nHTTP 200\n[Captures]\ntoken: jsonpath \"$.target\"\n",
    )
    .unwrap();
    let content = "# @name order\n# @before order.js\nPOST {{host}}/a?page=1\nX-Old: 1\nX-Token: {{token}}\n```\nwritten\n```\nHTTP 200\n\n# @onError again.js\nGET {{host}}/status/{{code}}\nHTTP 200\n";
    let file = root.join("shop.hurl");
    std::fs::write(&file, content).unwrap();
    let entries = hooks::entry_hooks(content, &Default::default()).unwrap();
    let report_dir = root.join("report");
    std::fs::create_dir_all(&report_dir).unwrap();
    let secrets = BTreeMap::from([("key".to_string(), "k3y".to_string())]);
    let run = ScriptedRun {
        base_args: ["host", "code"]
            .iter()
            .zip([host.as_str(), "500"])
            .flat_map(|(k, v)| ["--variable".to_string(), format!("{k}={v}")])
            .collect(),
        report_dir,
        host: ScriptHost::new(scripts),
        vars: BTreeMap::from([
            ("host".to_string(), json!(host)),
            ("code".to_string(), json!(500)),
        ]),
        sources: BTreeMap::from([("host".to_string(), ".hurl/.env".to_string())]),
        secrets: secrets.clone(),
        profile: None,
        from_entry: None,
        to_entry: None,
        quiet: true,
        isolated: false,
        scripts: Default::default(),
        call_path: String::new(),
        depth: 0,
        auth: None,
        passed: Default::default(),
    };
    assert_eq!(hooks::run_file(run, &file, &entries).unwrap(), 0);

    let log = hurl_runner::runlog::take(&file.display().to_string(), &secrets).unwrap();
    let steps = log["steps"].as_array().unwrap();
    let shape: Vec<_> = steps
        .iter()
        .map(|s| {
            let status = &s["entry"]["calls"][0]["response"]["status"];
            (
                s["line"].as_u64(),
                s["attempt"].as_u64(),
                status.as_u64(),
                s["result"].as_u64(),
            )
        })
        .collect();
    // The order, the login it ran, the failed attempt and the one that worked.
    assert_eq!(
        shape,
        [
            (Some(3), Some(1), None, Some(0)),
            (Some(1), Some(1), Some(200), None),
            (Some(12), Some(1), Some(500), None),
            (Some(12), Some(2), None, Some(1)),
        ],
        "{log:#}"
    );
    let part = |step: usize, part: &str, name: &str| {
        steps[step]["sent"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["part"] == part && p["name"].as_str().unwrap_or("") == name)
            .cloned()
            .unwrap_or_else(|| panic!("no {part} {name}: {log:#}"))
    };
    let script = |name: &str, line: u32| json!({"kind": "script", "script": name, "line": line});
    assert_eq!(
        part(0, "query", "page"),
        json!({"part": "query", "name": "page", "op": "changed", "before": "1", "value": "2", "by": script("order.js", 5)})
    );
    assert_eq!(
        part(0, "header", "X-Sig"),
        json!({"part": "header", "name": "X-Sig", "op": "added", "value": "***", "by": script("lib/sign.js", 2)})
    );
    assert_eq!(part(0, "header", "X-Old")["op"], "removed");
    assert_eq!(part(0, "body", "")["before"], "written\n");
    assert_eq!(part(0, "body", "")["value"], "changed");
    assert_eq!(
        part(0, "header", "X-Token")["by"],
        json!({"kind": "file", "line": 5})
    );
    assert!(part(0, "cookie", "sid")["by"]["from"]
        .as_str()
        .unwrap()
        .ends_with("_login.hurl#1"));
    assert_eq!(steps[0]["variables"][1]["by"], script("order.js", 3));
    assert_eq!(steps[1]["parent"], steps[0]["id"]);
    assert_eq!(steps[1]["calledBy"], script("order.js", 2));
    assert_eq!(steps[1]["key"], "7");
    assert_eq!(
        steps[1]["variables"][1]["by"],
        json!({"kind": "call", "script": "order.js", "line": 2})
    );
    assert_eq!(steps[2]["retriedBy"], script("again.js", 2));
    assert_eq!(steps[2]["entry"]["hooks"][0]["script"], "again.js");
    assert!(steps[2]["entry"]["calls"][0]["response"]["bodyText"]
        .as_str()
        .unwrap()
        .contains("/status/500"));
}

#[test]
fn a_retry_can_wait_longer_than_a_hook_may_run() {
    let p = Project::new(
        &[(
            "wait.js",
            "console.log('attempt', event.attempt);\nif (event.canRetry) retry({ wait: 400, vars: { code: 200 } });\n",
        )],
        &[(
            "limited.hurl",
            "# @onError wait.js\nGET {{host}}/status/{{code}}\nHTTP 200\n",
        )],
    );
    let mut runner = p.runner_with(
        "limited.hurl",
        hooks::ScriptsConfig {
            timeout_ms: Some(300),
            ..Default::default()
        },
        &[("code", "429")],
    );
    let started = std::time::Instant::now();
    let done = runner.run_entry(1, true).unwrap();
    assert_eq!(done.exit_code, 0, "{:?}", done.failures);
    assert_eq!(done.retries, 1);
    assert!(started.elapsed() >= std::time::Duration::from_millis(400));
}

#[test]
fn a_failing_hook_keeps_its_logs() {
    let p = Project::new(
        &[(
            "breaks.js",
            "console.log('body was', response.status);\nnull.y;\n",
        )],
        &[(
            "main.hurl",
            "# @after breaks.js\nGET {{host}}/status/200\nHTTP 200\n",
        )],
    );
    let mut runner = p.runner_with("main.hurl", hooks::ScriptsConfig::default(), &[]);
    let broken = runner.run_entry(1, true).unwrap();
    assert!(
        broken.logs.iter().any(|(_, _, m)| m == "body was 200"),
        "{:?}",
        broken.logs
    );
    assert_eq!(broken.hooks[0]["logs"][0]["message"], "body was 200");
    assert!(broken.hooks[0]["error"].is_string());
}
