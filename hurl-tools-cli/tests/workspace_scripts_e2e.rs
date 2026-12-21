//! Scripting across a workspace, end to end with the `hurl-tools` binary and a local API:
//! the cases found by testing the examples workspace against public APIs.
//!
//! - Workspace hooks for every request still run when a project adds its own.
//! - `hurl-tools run` with `files.patterns` runs each nested project with its own settings.
//! - Errors in a request a hook changed name the real file and line, not a temporary copy.
//! - Console output of every attempt of a retried request is kept.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_hurl-tools");

/// Answers with JSON naming the request's target and headers; `/status/<code>` answers
/// with that code.
fn echo_server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut line = String::new();
            if reader.read_line(&mut line).is_err() {
                continue;
            }
            let target = line.split_whitespace().nth(1).unwrap_or("/").to_string();
            let mut headers = serde_json::Map::new();
            let mut len = 0;
            loop {
                let mut h = String::new();
                if reader.read_line(&mut h).unwrap_or(0) == 0 {
                    break;
                }
                let h = h.trim_end();
                if h.is_empty() {
                    break;
                }
                if let Some((k, v)) = h.split_once(':') {
                    if k.eq_ignore_ascii_case("content-length") {
                        len = v.trim().parse().unwrap_or(0);
                    }
                    headers.insert(k.to_ascii_lowercase(), v.trim().into());
                }
            }
            let mut body = vec![0; len];
            let _ = reader.read_exact(&mut body);
            let out = serde_json::json!({"target": target, "headers": headers}).to_string();
            let code: u16 = target
                .strip_prefix("/status/")
                .and_then(|c| c.parse().ok())
                .unwrap_or(200);
            let mut s = stream;
            let _ = write!(
                s,
                "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}",
                out.len()
            );
        }
    });
    format!("http://{addr}")
}

fn write(path: &Path, text: &str) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A workspace with a shared hook and two projects with hooks of their own.
fn workspace(host: &str) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    write(
        &root.join(".hurl/settings.json"),
        &format!(
            r#"{{"variables": {{"inline": {{"host": "{host}", "client": "examples"}}}},
                "files": {{"patterns": ["**/*.hurl"]}},
                "scripts": {{"before": ["identify.js"]}}}}"#
        ),
    );
    write(
        &root.join(".hurl/scripts/identify.js"),
        r#"request.headers.set("X-Client", vars.get("client"));"#,
    );
    // Project "a": its own hook for every request, and its own variable.
    write(
        &root.join("a/.hurl/settings.json"),
        r#"{"variables": {"inline": {"who": "project-a"}}, "scripts": {"before": ["tag.js"]}}"#,
    );
    write(
        &root.join("a/.hurl/scripts/tag.js"),
        r#"request.headers.set("X-Who", vars.get("who"));"#,
    );
    write(
        &root.join("a/api.hurl"),
        "# A request both hooks change.\n\nGET {{host}}/a\nHTTP 200\n[Asserts]\njsonpath \"$.headers['x-client']\" == \"examples\"\njsonpath \"$.headers['x-who']\" == \"project-a\"\n",
    );
    // Project "b": a request that fails on purpose after both hooks changed it, and a
    // retried request that logs on each attempt.
    write(
        &root.join("b/.hurl/settings.json"),
        r#"{"variables": {"inline": {"who": "project-b"}}, "run": {"continueOnError": true}}"#,
    );
    write(
        &root.join("b/.hurl/scripts/again.js"),
        "console.log(`attempt ${event.attempt}`);\nif (event.canRetry) retry();\n",
    );
    write(
        &root.join("b/fails.hurl"),
        "# Fails at line 6, after identify.js added a header.\n\nGET {{host}}/b\nHTTP 200\n[Asserts]\njsonpath \"$.target\" == \"/nope\"\n\n# @onError again.js\nGET {{host}}/status/500\nHTTP 200\n",
    );
    tmp
}

fn run(dir: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(BIN)
        .arg("run")
        .args(["--no-color"])
        .args(args)
        .current_dir(dir)
        .env_remove("HURL_TOOLS_LOG")
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn a_workspace_run_gives_each_project_its_settings_and_keeps_workspace_hooks() {
    let host = echo_server();
    let ws = workspace(&host);
    let (code, _, err) = run(ws.path(), &["a/api.hurl"]);
    assert_eq!(code, 0, "{err}");

    // From the workspace root with no files: files.patterns finds both projects, and each
    // runs with its own settings (a's `who` and tag.js) plus the workspace's identify.js.
    let (code, _, err) = run(ws.path(), &[]);
    assert_eq!(code, 4, "{err}");
    assert!(!err.contains("not found"), "{err}");
    assert!(!err.contains("a/api.hurl:"), "project a passes: {err}");
}

#[test]
fn errors_in_a_changed_request_point_at_the_real_file_and_line() {
    let host = echo_server();
    let ws = workspace(&host);
    let (code, _, err) = run(&ws.path().join("b"), &["fails.hurl"]);
    assert_eq!(code, 4, "{err}");
    assert!(err.contains("fails.hurl:6:"), "{err}");
    assert!(!err.contains("edited-"), "{err}");
}

#[test]
fn a_retried_request_keeps_the_console_output_of_every_attempt() {
    let host = echo_server();
    let ws = workspace(&host);
    let (_, _, err) = run(&ws.path().join("b"), &["fails.hurl"]);
    for n in 1..=3 {
        assert!(err.contains(&format!("attempt {n}")), "attempt {n}: {err}");
    }
}

#[test]
fn reports_and_traces_cover_every_project_with_one_test_per_file() {
    let host = echo_server();
    let ws = workspace(&host);
    let (code, _, err) = run(
        ws.path(),
        &[
            "-f",
            "junit",
            "-o",
            "out/results.xml",
            "--trace",
            "out/trace.json",
        ],
    );
    assert_eq!(code, 4, "{err}");
    let xml = std::fs::read_to_string(ws.path().join("out/results.xml")).unwrap();
    // Not one test per request, per retry or per temporary copy.
    assert_eq!(xml.matches("<testcase").count(), 2, "{xml}");
    assert!(!xml.contains("edited-"), "{xml}");
    assert_eq!(xml.matches("<failure>").count(), 1, "{xml}");
    // The report names files with the platform's separator.
    assert!(
        xml.replace('\\', "/").contains("a/api.hurl\" time="),
        "{xml}"
    );
    // One trace for both projects.
    let trace: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(ws.path().join("out/trace.json")).unwrap())
            .unwrap();
    assert_eq!(
        trace["run"]["files"].as_array().unwrap().len(),
        2,
        "{trace}"
    );
    assert_eq!(trace["run"]["exitCode"], 4);
}

/// A project whose hooks change a request on the file's first line (no comment lines
/// above it to make room), throw, or are handled by an onError skip.
fn first_line_project(host: &str) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    write(
        &root.join(".hurl/settings.json"),
        &format!(
            r#"{{"variables": {{"inline": {{"host": "{host}"}}}}, "scripts": {{"before": ["tag.js"]}}, "run": {{"continueOnError": true}}}}"#
        ),
    );
    write(
        &root.join(".hurl/scripts/tag.js"),
        r#"request.headers.set("X-A", "1"); request.headers.set("X-B", "2");"#,
    );
    write(&root.join(".hurl/scripts/throws.js"), "undefined.boom;\n");
    write(
        &root.join(".hurl/scripts/tolerate.js"),
        "skip(`tolerated ${event.status}`);\n",
    );
    write(
        &root.join(".hurl/scripts/keep.js"),
        r#"vars.set("kept", "from-a-hook");"#,
    );
    write(
        &root.join("top.hurl"),
        "GET {{host}}/status/500\nHTTP 200\n\n# @before throws.js\nGET {{host}}/a\nHTTP 200\n\n# @onError tolerate.js\nGET {{host}}/status/404\nHTTP 200\n\nGET {{host}}/last\nHTTP 200\n",
    );
    write(
        &root.join("keep.hurl"),
        "# @after keep.js\nGET {{host}}/a\nHTTP 200\n\nGET {{host}}/b?k={{kept}}\nHTTP 200\n[Asserts]\njsonpath \"$.target\" == \"/b?k=from-a-hook\"\n",
    );
    tmp
}

#[test]
fn a_changed_first_request_is_reported_at_the_real_file_and_line() {
    let host = echo_server();
    let p = first_line_project(&host);
    let (_, _, err) = run(p.path(), &["top.hurl"]);
    assert!(err.contains("top.hurl:2:6"), "{err}");
    assert!(err.contains(" 2 | HTTP 200"), "{err}");
    assert!(!err.contains("edited-"), "{err}");
    let (_, out, _) = run(p.path(), &["--json", "top.hurl"]);
    assert!(!out.contains("edited-"), "{out}");
}

#[test]
fn a_failure_stops_a_scripted_file_as_it_stops_hurl_and_says_so() {
    let host = echo_server();
    let p = first_line_project(&host);
    write(
        &p.path().join(".hurl/settings.json"),
        &format!(
            r#"{{"variables": {{"inline": {{"host": "{host}"}}}}, "scripts": {{"before": ["tag.js"]}}}}"#
        ),
    );
    let (code, out, err) = run(p.path(), &["--json", "top.hurl"]);
    assert_eq!(code, 4, "{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    assert_eq!(
        v["files"][0]["entries"].as_array().unwrap().len(),
        1,
        "{out}"
    );
    let (_, _, err) = run(p.path(), &["top.hurl"]);
    assert!(
        err.contains("top.hurl:1 failed, so the 3 requests after it didn't run"),
        "{err}"
    );
}

#[test]
fn a_hook_that_throws_fails_its_request_and_the_file_goes_on() {
    let host = echo_server();
    let p = first_line_project(&host);
    let (code, out, err) = run(p.path(), &["--json", "top.hurl"]);
    assert_ne!(code, 0, "{err}");
    let v: serde_json::Value = serde_json::from_str(&out).unwrap();
    let entries = v["files"][0]["entries"].as_array().unwrap();
    assert_eq!(entries.len(), 4, "every request ran: {out}");
    // The onError handler that skipped request 3 shows with its hooks, and as skipped.
    assert_eq!(entries[2]["skipped"], "tolerated 404");
    assert!(
        entries[2]["hooks"]
            .as_array()
            .unwrap()
            .iter()
            .any(|h| h["phase"] == "onError" && h["script"] == "tolerate.js"),
        "{}",
        entries[2]
    );
    let (_, _, err) = run(p.path(), &["top.hurl"]);
    assert!(
        err.contains("skipped: Assert status code (skipped by tolerate.js)"),
        "{err}"
    );
}

#[test]
fn variables_hooks_set_are_cached_for_a_request_sent_on_its_own() {
    let host = echo_server();
    let p = first_line_project(&host);
    let (code, _, err) = run(p.path(), &["--cache-captures", "keep.hurl"]);
    assert_eq!(code, 0, "{err}");
    let (code, _, err) = run(p.path(), &["--at-line", "5", "keep.hurl"]);
    assert_eq!(code, 0, "{err}");
}

#[test]
fn a_file_kept_in_the_hurl_folder_stays_in_its_project_after_runs() {
    let host = echo_server();
    let p = first_line_project(&host);
    let root = p.path();
    write(
        &root.join(".hurl/cache/scratch.hurl"),
        "GET {{host}}/a\nHTTP 200\n[Captures]\nscratched: jsonpath \"$.target\"\n",
    );
    for _ in 0..2 {
        let (code, _, err) = run(root, &["--cache-captures", ".hurl/cache/scratch.hurl"]);
        assert_eq!(code, 0, "{err}");
    }
    let cache = std::fs::read_to_string(root.join(".hurl/.env.cache")).unwrap_or_default();
    assert!(cache.contains("scratched"), "{cache}");
    assert!(!root.join(".hurl/cache/.hurl/.env.cache").exists());
}
