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
            let mut s = stream;
            write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\n{cookie}Content-Length: {}\r\nConnection: close\r\n\r\n{out}", out.len()).unwrap();
        }
    });
    format!("http://{addr}")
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
