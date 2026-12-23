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

/// A project whose requests pass only when their hook ran, with a helper the hook of
/// another file loops over.
fn hooked_folder(host: &str) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    write(
        &root.join(".hurl/settings.json"),
        &format!(r#"{{"variables": {{"inline": {{"host": "{host}"}}}}}}"#),
    );
    write(
        &root.join(".hurl/scripts/tag.js"),
        r#"request.headers.set("X-Tag", "hook");"#,
    );
    write(
        &root.join(".hurl/scripts/each.js"),
        r#"for (const code of [200, 500, 200]) hurl.run("code.hurl", { vars: { code }, key: code });"#,
    );
    write(
        &root.join("tests/tagged.hurl"),
        "# @before tag.js\nGET {{host}}/a\nHTTP 200\n[Asserts]\njsonpath \"$.headers['x-tag']\" == \"hook\"\n",
    );
    write(
        &root.join("tests/_needs_input.hurl"),
        "GET {{host}}/{{nobody_sets_this}}\nHTTP 200\n",
    );
    write(
        &root.join("tests/.hurl-notes/plain.hurl"),
        "GET {{host}}/plain\nHTTP 200\n",
    );
    write(
        &root.join("loop/each.hurl"),
        "# @after each.js\nGET {{host}}/start\nHTTP 200\n",
    );
    write(
        &root.join("loop/code.hurl"),
        "GET {{host}}/status/{{code}}\nHTTP 200\n",
    );
    tmp
}

#[test]
fn a_folder_runs_like_its_files_with_hooks_and_without_helpers() {
    let host = echo_server();
    let p = hooked_folder(&host);
    for folder in ["tests", "tests/", "./tests"] {
        let (code, _, err) = run(p.path(), &[folder]);
        assert_eq!(code, 0, "{folder}: {err}");
        assert!(err.contains("2 files, 2 requests: 2 passed"), "{err}");
    }
    // A helper runs when it is named, and a file named beside its folder runs once.
    let (code, _, err) = run(p.path(), &["tests", "tests/_needs_input.hurl"]);
    assert_ne!(code, 0, "{err}");
    let (code, _, err) = run(p.path(), &["tests/tagged.hurl", "tests"]);
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("2 files, 2 requests"), "{err}");
}

#[test]
fn a_folder_of_several_projects_keeps_options_spelled_like_it() {
    let host = echo_server();
    let ws = workspace(&host);
    write(
        &ws.path().join("a/.hurl/settings.json"),
        r#"{"variables": {"inline": {"who": "project-a"}}, "scripts": {"before": ["tag.js"]}, "profiles": {"a": {}}}"#,
    );
    write(
        &ws.path().join("a/nested/.hurl/settings.json"),
        r#"{"profiles": {"a": {}}}"#,
    );
    write(
        &ws.path().join("a/nested/n.hurl"),
        "GET {{host}}/n\nHTTP 200\n",
    );
    let (code, _, err) = run(ws.path(), &["--profile", "a", "a"]);
    assert_eq!(code, 0, "{err}");
    assert!(
        err.contains("api.hurl: passed") && err.contains("n.hurl: passed"),
        "{err}"
    );
}

#[test]
fn a_folder_without_tests_is_an_error() {
    let host = echo_server();
    let p = hooked_folder(&host);
    std::fs::create_dir_all(p.path().join("empty")).unwrap();
    let (code, _, err) = run(p.path(), &["empty"]);
    assert_ne!(code, 0);
    assert!(err.contains("No .hurl files to run in empty"), "{err}");
}

#[test]
fn a_failed_file_in_a_loop_fails_the_run_and_its_report() {
    let host = echo_server();
    let p = hooked_folder(&host);
    let report = ["-f", "junit", "-o", "out.xml", "loop"];
    let (code, _, err) = run(p.path(), &report);
    assert_eq!(code, 4, "{err}");
    assert!(
        err.contains(
            "loop/code.hurl[500]' failed: line 2: Assert status code: actual value is <500>"
        ),
        "{err}"
    );
    assert!(!err.contains("code.hurl[200]' failed"), "{err}");
    let xml = std::fs::read_to_string(p.path().join("out.xml")).unwrap();
    assert!(
        xml.contains("failures=\"1\"") && xml.contains("[500]"),
        "{xml}"
    );

    // Also when the script stops the file for it.
    write(
        &p.path().join(".hurl/scripts/each.js"),
        r#"const r = hurl.run("code.hurl", { vars: { code: 500 } }); if (r.failed) hurl.stop("bad");"#,
    );
    let (code, _, err) = run(p.path(), &["loop"]);
    assert_eq!(code, 4, "{err}");

    // A script that expects the failure says so.
    write(
        &p.path().join(".hurl/scripts/each.js"),
        r#"const r = hurl.run("code.hurl", { vars: { code: 500 }, allowFailure: true }); test("down", () => expect(r.failed).toBe(true));"#,
    );
    let (code, _, err) = run(p.path(), &["loop"]);
    assert_eq!(code, 0, "{err}");
}

#[test]
fn captures_are_ignored_by_git_in_a_project_made_by_hand() {
    let host = echo_server();
    let p = hooked_folder(&host);
    write(
        &p.path().join("login.hurl"),
        "GET {{host}}/login\nHTTP 200\n[Captures]\ntoken: jsonpath \"$.target\"\n",
    );
    let (code, _, err) = run(p.path(), &["--cache-captures", "login.hurl"]);
    assert_eq!(code, 0, "{err}");
    let hurl = p.path().join(".hurl");
    assert!(std::fs::read_to_string(hurl.join(".env.cache"))
        .unwrap()
        .contains("token="));
    assert!(std::fs::read_to_string(hurl.join(".gitignore"))
        .unwrap()
        .contains(".env.cache"));
}

#[test]
fn a_request_runs_with_its_hooks_while_another_has_a_syntax_error() {
    let host = echo_server();
    let dir = tempfile::tempdir().unwrap();
    write(
        &dir.path().join(".hurl/scripts/mark.js"),
        "request.headers.set('X-Mark', 'yes');\n",
    );
    let text = format!(
        "GET {host}/a\n[Nope]\n\n# @before mark.js\nGET {host}/b\nHTTP 200\n[Asserts]\njsonpath \"$.headers['x-mark']\" == \"yes\"\n\nGET {host}/c\nHTTP 200\n\npo\n"
    );
    let file = dir.path().join("typing.hurl");
    write(&file, &text);
    let run = |args: &[&str]| {
        let out = Command::new(BIN)
            .args(["run", "typing.hurl"])
            .args(args)
            .current_dir(dir.path())
            .output()
            .unwrap();
        (
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        )
    };
    for line in ["5", "10"] {
        let (code, stderr) = run(&["--at-line", line]);
        assert_eq!(code, Some(0), "{stderr}");
        assert!(
            stderr.contains("lines 1, 13 have syntax errors"),
            "{stderr}"
        );
    }
    // The broken one, a run through it, and the whole file still stop at the error.
    for args in [&["--at-line", "1"][..], &["--to-line", "5"], &[]] {
        let (code, stderr) = run(args);
        assert_eq!(code, Some(2), "{args:?}: {stderr}");
        assert!(stderr.contains("typing.hurl:2:"), "{args:?}: {stderr}");
    }
    assert_eq!(std::fs::read_to_string(&file).unwrap(), text);
}

#[test]
fn captures_of_one_profile_never_reach_another() {
    let host = echo_server();
    let p = tempfile::tempdir().unwrap();
    let root = p.path();
    write(
        &root.join(".hurl/settings.json"),
        &format!(
            r#"{{"variables": {{"inline": {{"host": "{host}"}}}},
                "profiles": {{"dev": {{}}, "staging eu": {{}}}}}}"#
        ),
    );
    write(
        &root.join("login.hurl"),
        "GET {{host}}/token-{{who}}\nHTTP 200\n[Captures]\ntoken: jsonpath \"$.target\"\n",
    );
    write(&root.join("me.hurl"), "GET {{host}}/me\nX-Token: {{token}}\nHTTP 200\n[Asserts]\njsonpath \"$.headers['x-token']\" == \"/token-{{who}}\"\n");
    let with = |profile: Option<&str>, who: &str, rest: &[&str]| {
        let who = format!("who={who}");
        let mut args = vec!["--cache-captures", "--variable", &who];
        if let Some(p) = profile {
            args.extend(["--profile", p]);
        }
        args.extend(rest);
        let (code, _, err) = run(root, &args);
        (code, err)
    };
    assert_eq!(with(Some("dev"), "dev", &["login.hurl"]).0, 0);
    assert_eq!(with(Some("dev"), "dev", &["me.hurl"]).0, 0);
    // Another profile, or none, has no token yet: nothing is sent.
    for other in [Some("staging eu"), None] {
        let (code, err) = with(other, "x", &["me.hurl"]);
        assert_eq!(code, 3, "{other:?}: {err}");
        assert!(
            err.contains("token was captured with profile \"dev\""),
            "{err}"
        );
    }
    // Each keeps its own.
    assert_eq!(with(Some("staging eu"), "eu", &["login.hurl"]).0, 0);
    assert_eq!(with(None, "none", &["login.hurl"]).0, 0);
    for (profile, who) in [
        (Some("dev"), "dev"),
        (Some("staging eu"), "eu"),
        (None, "none"),
    ] {
        let (code, err) = with(profile, who, &["me.hurl"]);
        assert_eq!(code, 0, "{profile:?}: {err}");
    }
    let ignore = std::fs::read_to_string(root.join(".hurl/.gitignore")).unwrap();
    assert_eq!(ignore.matches(".env.cache").count(), 1, "{ignore}");
    for name in [".env.cache", ".env.cache.dev", ".env.cache.staging%20eu"] {
        assert!(root.join(".hurl").join(name).exists(), "{name}");
    }
}

#[test]
fn hooks_see_earlier_results_of_their_own_profile_only() {
    let host = echo_server();
    let p = tempfile::tempdir().unwrap();
    let root = p.path();
    write(
        &root.join(".hurl/settings.json"),
        &format!(
            r#"{{"variables": {{"inline": {{"host": "{host}"}}}}, "profiles": {{"dev": {{}}, "prod": {{}}}}}}"#
        ),
    );
    write(
        &root.join(".hurl/scripts/token.js"),
        r#"request.headers.set("X-Token", steps.login?.captures.token ?? "none");"#,
    );
    write(
        &root.join("api.hurl"),
        "# @name login\nGET {{host}}/secret\nHTTP 200\n[Captures]\ntoken: jsonpath \"$.target\"\n\n# @before token.js\nGET {{host}}/me\nHTTP 200\n[Asserts]\njsonpath \"$.headers['x-token']\" == {{want}}\n",
    );
    let me = |profile: &str, want: &str| {
        let want = format!("want={want}");
        let args = ["--profile", profile, "--variable", &want, "--at-line", "8"];
        let (code, _, err) = run(root, &[&args[..], &["api.hurl"]].concat());
        assert_eq!(code, 0, "{profile} {want}: {err}");
    };
    let (code, _, err) = run(root, &["--profile", "dev", "--to-line", "2", "api.hurl"]);
    assert_eq!(code, 0, "{err}");
    me("dev", "/secret");
    // The prod run keeps the login's dev result in the cache, and still doesn't use it.
    me("prod", "none");
    me("prod", "none");
    me("dev", "/secret");
}

#[test]
fn each_profile_keeps_its_own_cookies() {
    let host = echo_server();
    let p = tempfile::tempdir().unwrap();
    let root = p.path();
    write(
        &root.join(".hurl/settings.json"),
        &format!(
            r#"{{"variables": {{"inline": {{"host": "{host}"}}}}, "profiles": {{"dev": {{}}, "x y": {{}}}}}}"#
        ),
    );
    write(
        &root.join(".hurl/scripts/login.js"),
        r#"cookies.set("sid", vars.get("who"), { domain: "127.0.0.1" });"#,
    );
    write(
        &root.join("login.hurl"),
        "# @after login.js\nGET {{host}}/login\nHTTP 200\n",
    );
    write(
        &root.join("sent.hurl"),
        "GET {{host}}/me\nHTTP 200\n[Asserts]\njsonpath \"$.headers.cookie\" == \"sid={{who}}\"\n",
    );
    write(
        &root.join("none.hurl"),
        "GET {{host}}/me\nHTTP 200\n[Asserts]\njsonpath \"$.headers.cookie\" not exists\n",
    );
    let ok = |profile: &str, who: &str, file: &str| {
        let who = format!("who={who}");
        let mut args = vec!["--variable", &who, file];
        if !profile.is_empty() {
            args.extend(["--profile", profile]);
        }
        let (code, _, err) = run(root, &args);
        assert_eq!(code, 0, "{profile:?} {file}: {err}");
    };
    ok("dev", "dev", "login.hurl");
    ok("dev", "dev", "sent.hurl");
    ok("x y", "", "none.hurl");
    ok("", "", "none.hurl");
    ok("x y", "xy", "login.hurl");
    ok("", "plain", "login.hurl");
    for (profile, who) in [("dev", "dev"), ("x y", "xy"), ("", "plain")] {
        ok(profile, who, "sent.hurl");
        let out = Command::new(BIN)
            .args(["cookies", "--json", "--profile", profile])
            .current_dir(root)
            .output()
            .unwrap();
        let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(doc["cookies"].as_array().unwrap().len(), 1, "{doc}");
        assert_eq!(doc["cookies"][0]["value"], who, "{doc}");
        assert!(doc["cookies"][0]["by"].is_object(), "{doc}");
    }
}
