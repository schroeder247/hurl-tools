use std::collections::BTreeMap;
use std::path::Path;
use std::time::Duration;

use hurl_script::{Header, HookInput, Phase, RequestInfo, ResponseInfo, ScriptHost};
use serde_json::json;

fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let scripts = tmp.path().join(".hurl/scripts");
    std::fs::create_dir_all(&scripts).unwrap();
    for (name, code) in files {
        let p = scripts.join(name);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, code).unwrap();
    }
    tmp
}

fn input(phase: Phase) -> HookInput {
    HookInput {
        phase,
        request: RequestInfo {
            file: "api.hurl".into(),
            index: 1,
            line: 3,
            method: "GET".into(),
            url: "{{host}}/users".into(),
            ..Default::default()
        },
        response: None,
        vars: BTreeMap::from([("host".to_string(), json!("http://x"))]),
        secrets: BTreeMap::from([("token".to_string(), "s3cret".to_string())]),
        profile: Some("dev".into()),
        steps: vec![],
        project: Default::default(),
        workspace: None,
        run: Default::default(),
        cookies: vec![],
        env: Default::default(),
        event: None,
    }
}

fn host(tmp: &tempfile::TempDir) -> ScriptHost {
    ScriptHost::new(tmp.path().join(".hurl/scripts"))
}

#[test]
fn before_hook_sets_variables_from_vars_and_secrets() {
    let tmp = project(&[
        ("util.js", "export const sign = (s) => `sig-${s.length}`;"),
        (
            "auth.js",
            r#"
            import { sign } from "./util.js";
            export function before({ request, vars, secrets, profile }) {
                vars.set("auth", sign(secrets.get("token")));
                vars.set("where", `${vars.get("host")} ${request.method} ${profile}`);
                console.log("token is", secrets.get("token"));
            }"#,
        ),
    ]);
    let out = host(&tmp)
        .run(Path::new("auth.js"), &input(Phase::Before))
        .unwrap();
    assert_eq!(out.vars["auth"], json!("sig-6"));
    assert_eq!(out.vars["where"], json!("http://x GET dev"));
    assert_eq!(
        out.logs[0].message, "token is ***",
        "secrets are redacted in logs"
    );
}

#[test]
fn after_hook_reads_the_response_and_records_tests() {
    let tmp = project(&[(
        "check.js",
        r#"
        export async function after({ response, vars, test, expect }) {
            const body = response.json();
            vars.set("first", body.users[0].id);
            await test("status is 200", () => expect(response.status).toBe(200));
            await test("json content", () => expect(response.headers.get("content-type")).toContain("json"));
            await test("has two users", () => expect(body.users).toHaveLength(2));
            await test("no error field", () => expect(body.error).toBeUndefined());
            await test("id in range", () => { expect(body.users[0].id).toBeGreaterThanOrEqual(7); expect(body.users[0].id).toBeLessThanOrEqual(7); });
        }"#,
    )]);
    let mut i = input(Phase::After);
    i.response = Some(ResponseInfo {
        status: 200,
        headers: vec![Header {
            name: "Content-Type".into(),
            value: "application/json".into(),
        }],
        body: Some(r#"{"users":[{"id":7}]}"#.into()),
        ..Default::default()
    });
    let out = host(&tmp).run(Path::new("scripts/check.js"), &i).unwrap();
    assert_eq!(out.vars["first"], json!(7));
    let results: Vec<_> = out
        .tests
        .iter()
        .map(|t| (t.name.as_str(), t.passed))
        .collect();
    assert_eq!(
        results,
        vec![
            ("status is 200", true),
            ("json content", true),
            ("has two users", false),
            ("no error field", true),
            ("id in range", true)
        ]
    );
    assert!(out.tests[2]
        .message
        .as_deref()
        .unwrap()
        .contains("to have length 2"));
}

#[test]
fn hooks_cannot_import_outside_the_scripts_folder() {
    let tmp = project(&[(
        "evil.js",
        r#"import "../settings.json" with { type: "json" }; export function before() {}"#,
    )]);
    std::fs::write(tmp.path().join(".hurl/settings.json"), "{}").unwrap();
    let err = host(&tmp)
        .run(Path::new("evil.js"), &input(Phase::Before))
        .unwrap_err()
        .to_string();
    assert!(err.contains("outside .hurl/scripts"), "{err}");
}

#[test]
fn importing_a_package_says_there_are_none() {
    let tmp = project(&[(
        "pkg.js",
        r#"import _ from "lodash"; export function before() {}"#,
    )]);
    let err = host(&tmp)
        .run(Path::new("pkg.js"), &input(Phase::Before))
        .unwrap_err()
        .to_string();
    assert!(err.contains("not npm packages"), "{err}");
}

#[test]
fn expect_matches_paths_objects_and_close_numbers() {
    let tmp = project(&[(
        "m.js",
        r#"
        export async function after({ test, expect }) {
            const o = { data: { items: [{ id: 3, tags: ["a"] }] }, n: 0.1 + 0.2 };
            await test("path", () => expect(o).toHaveProperty("data.items.0.id"));
            await test("path value", () => expect(o).toHaveProperty(["data", "items", "0", "id"], 3));
            await test("path wrong value", () => expect(o).toHaveProperty("data.items.0.id", 4));
            await test("missing path", () => expect(o).not.toHaveProperty("data.nope"));
            await test("partial", () => expect(o).toMatchObject({ data: { items: [{ id: 3 }] } }));
            await test("partial mismatch", () => expect(o).toMatchObject({ data: { items: [{ id: 4 }] } }));
            await test("close", () => expect(o.n).toBeCloseTo(0.3, 5));
            await test("nan", () => expect(Number("x")).toBeNaN());
        }"#,
    )]);
    let out = host(&tmp)
        .run(Path::new("m.js"), &input(Phase::After))
        .unwrap();
    let results: Vec<_> = out
        .tests
        .iter()
        .map(|t| (t.name.as_str(), t.passed))
        .collect();
    assert_eq!(
        results,
        vec![
            ("path", true),
            ("path value", true),
            ("path wrong value", false),
            ("missing path", true),
            ("partial", true),
            ("partial mismatch", false),
            ("close", true),
            ("nan", true)
        ]
    );
}

#[test]
fn hooks_have_no_file_or_network_access() {
    let tmp = project(&[(
        "probe.js",
        r#"
        export function before({ vars }) {
            vars.set("deno", typeof Deno === "undefined" ? "none" : Object.keys(Deno).join(","));
            vars.set("fetch", typeof fetch);
            vars.set("require", typeof require);
        }"#,
    )]);
    let out = host(&tmp)
        .run(Path::new("probe.js"), &input(Phase::Before))
        .unwrap();
    assert_eq!(out.vars["fetch"], json!("undefined"));
    assert_eq!(out.vars["require"], json!("undefined"));
    let deno = out.vars["deno"].as_str().unwrap();
    assert!(
        !deno.contains("readFile") && !deno.contains("open"),
        "{deno}"
    );
}

#[test]
fn runaway_hooks_are_stopped() {
    let tmp = project(&[("loop.js", "export function before() { for (;;) {} }")]);
    let err = host(&tmp)
        .with_timeout(Duration::from_millis(300))
        .run(Path::new("loop.js"), &input(Phase::Before))
        .unwrap_err()
        .to_string();
    assert!(err.contains("timed out after 300 ms"), "{err}");
    assert!(err.contains("scripts.timeoutMs"), "{err}");
}

/// Without a heap limit V8 aborted the whole process (no results, no cache).
#[test]
fn hooks_that_run_out_of_memory_fail_alone() {
    let tmp = project(&[(
        "mem.js",
        "export function before() { const a = []; for (;;) a.push(new Array(1e6).fill(1.5)); }",
    )]);
    let err = host(&tmp)
        .with_timeout(Duration::from_secs(60))
        .run(Path::new("mem.js"), &input(Phase::Before))
        .unwrap_err()
        .to_string();
    assert!(err.contains("ran out of memory"), "{err}");
}

#[test]
fn errors_name_the_script_and_line() {
    let tmp = project(&[("bad.js", "export function before() {\n  null.x;\n}")]);
    let err = host(&tmp)
        .run(Path::new("bad.js"), &input(Phase::Before))
        .unwrap_err()
        .to_string();
    assert!(err.contains("bad.js:2"), "{err}");
}

#[test]
fn missing_phase_function_is_reported() {
    let tmp = project(&[("only_after.js", "export function after() {}")]);
    let err = host(&tmp)
        .run(Path::new("only_after.js"), &input(Phase::Before))
        .unwrap_err()
        .to_string();
    assert!(err.contains("no exported before()"), "{err}");
}

#[test]
fn hooks_read_earlier_steps_by_name_and_index() {
    let tmp = project(&[(
        "use.js",
        r#"
        export function before({ steps, vars }) {
            vars.set("token", steps["login"].response.json().token);
            vars.set("user", steps[1].captures.user_id);
            vars.set("type", steps.login.response.headers.get("content-type"));
            vars.set("cached", steps.login.fromCache);
            vars.set("missing", steps[9] === undefined);
        }"#,
    )]);
    let mut i = input(Phase::Before);
    i.steps = vec![hurl_script::StepInfo {
        index: 1,
        line: 1,
        name: Some("login".into()),
        method: "POST".into(),
        url: "{{host}}/login".into(),
        captures: BTreeMap::from([("user_id".to_string(), json!(42))]),
        response: Some(hurl_script::ResponseInfo {
            status: 200,
            headers: vec![hurl_script::Header {
                name: "Content-Type".into(),
                value: "application/json".into(),
            }],
            body: Some(r#"{"token":"abc"}"#.into()),
            ..Default::default()
        }),
        from_cache: true,
        ..Default::default()
    }];
    let out = host(&tmp).run(Path::new("use.js"), &i).unwrap();
    assert_eq!(out.vars["token"], json!("abc"));
    assert_eq!(out.vars["user"], json!(42));
    assert_eq!(out.vars["type"], json!("application/json"));
    assert_eq!(out.vars["cached"], json!(true));
    assert_eq!(out.vars["missing"], json!(true));
}

#[test]
fn cookies_a_jar_or_header_cannot_hold_are_refused() {
    let tmp = project(&[(
        "bad.js",
        r#"const on = { domain: "x.test" };
        const why = (f) => { try { f(); return "ok"; } catch (e) { return e.message; } };
        vars.set("why", [
            () => cookies.set("a", "1;2", on),
            () => cookies.set("a", "1\t2", on),
            () => cookies.set("a b", "1", on),
            () => cookies.set("", "1", on),
            () => cookies.set("a", "1", { domain: "http://x.test" }),
            () => cookies.set("a", "1", { ...on, path: "x" }),
            () => cookies.set("a", "1", { ...on, expires: new Date("never") }),
            () => cookies.set({ name: "a", value: "b=c \"é\"", ...on, expires: 1999.5 }),
        ].map(why));"#,
    )]);
    let out = host(&tmp)
        .run(Path::new("bad.js"), &input(Phase::Before))
        .unwrap();
    assert_eq!(
        out.vars["why"],
        serde_json::json!([
            "a cookie's value can't contain \";\"",
            "a cookie's value can't contain \"\\t\"",
            "a cookie's name can't contain \" \"",
            "cookies.set(): give a name",
            "a cookie's domain can't contain \":\"",
            "a cookie's path starts with /",
            "a cookie's expires is a Date or a Unix time in seconds",
            "ok",
        ])
    );
    assert_eq!(out.cookies.len(), 1);
}

#[test]
fn before_hooks_change_the_request_and_reach_project_data() {
    let tmp = project(&[(
        "edit.js",
        r#"export function before({ request, project, vars, secrets, cookies, hurl, run }) {
            request.headers.set("X-Sig", project.variables.host + "|" + project.sources.host);
            request.headers.delete("X-Old");
            request.query.set("page", 2);
            request.body.set({ id: hurl.newUuid().length, env: hurl.getEnv("HOME_X") });
            vars.set("auth", request.headers.get("authorization"));
            vars.set("from", vars.source("host"));
            vars.set("os", run.os + ":" + run.phase + ":" + run.id);
            vars.persist("saved", 5, { local: true });
            project.variables.direct = "yes";
            secrets.set("api_key", "k-1");
            vars.set("sid", cookies.get("sid"));
            cookies.set("theme", "dark", { domain: "example.com" });
            cookies.delete("old");
            vars.set("query", request.query.toObject());
        }"#,
    )]);
    let mut i = input(Phase::Before);
    i.request.headers = vec![
        Header {
            name: "Authorization".into(),
            value: "Bearer t".into(),
        },
        Header {
            name: "X-Old".into(),
            value: "1".into(),
        },
    ];
    i.request.query = vec![Header {
        name: "q".into(),
        value: "a".into(),
    }];
    i.project.sources = BTreeMap::from([("host".to_string(), ".env".to_string())]);
    i.run.os = "linux".into();
    i.run.id = "r1".into();
    i.env = BTreeMap::from([("HOME_X".to_string(), "/h".to_string())]);
    i.cookies = vec![hurl_script::JarCookie {
        domain: "example.com".into(),
        path: "/".into(),
        name: "sid".into(),
        value: "abc".into(),
        ..Default::default()
    }];
    let out = host(&tmp).run(Path::new("edit.js"), &i).unwrap();
    let edits = out.request.expect("request edits");
    assert_eq!(edits.headers[0].op, "set");
    assert_eq!(edits.headers[0].value.as_deref(), Some("http://x|.env"));
    assert_eq!(edits.headers[1].op, "delete");
    assert_eq!(edits.query[0].value.as_deref(), Some("2"));
    assert_eq!(edits.content_type.as_deref(), Some("application/json"));
    let body: serde_json::Value = serde_json::from_str(edits.body.as_deref().unwrap()).unwrap();
    assert_eq!(body, json!({"id": 36, "env": "/h"}));
    assert_eq!(out.vars["auth"], json!("Bearer t"));
    assert_eq!(out.vars["from"], json!(".env"));
    assert_eq!(out.vars["os"], json!("linux:before:r1"));
    assert_eq!(out.vars["direct"], json!("yes"));
    assert_eq!(out.vars["sid"], json!("abc"));
    assert_eq!(out.vars["query"], json!({"q": "a", "page": "2"}));
    assert_eq!(out.persist[0].name, "saved");
    assert!(out.persist[0].local);
    assert_eq!(out.secrets["api_key"], "k-1");
    assert_eq!(out.cookies.len(), 2);
}

#[test]
fn after_hooks_read_the_whole_response_and_cannot_edit_the_request() {
    let tmp = project(&[(
        "read.js",
        r#"export function after({ request, response, vars }) {
            vars.set("values", response.headers.getAll("x-a"));
            vars.set("version", response.version);
            vars.set("cookie", response.cookies[0].name);
            vars.set("total", response.timings.total);
            vars.set("redirect", response.redirects[0].status);
            vars.set("bytes", Array.from(response.bytes()));
            vars.set("sent", request.sent && request.headers.get("x-req"));
            vars.set("canEdit", typeof request.headers.set);
        }"#,
    )]);
    let mut i = input(Phase::After);
    i.request.sent = true;
    i.request.headers = vec![Header {
        name: "X-Req".into(),
        value: "hi".into(),
    }];
    i.response = Some(ResponseInfo {
        status: 200,
        headers: vec![
            Header {
                name: "X-A".into(),
                value: "1".into(),
            },
            Header {
                name: "X-A".into(),
                value: "2".into(),
            },
        ],
        body: None,
        body_base64: Some("AAEC/w==".into()),
        version: Some("HTTP/2".into()),
        cookies: vec![json!({"name": "sid", "value": "abc"})],
        timings: Some(json!({"total": 397})),
        redirects: vec![json!({"url": "http://x/r", "status": 302, "headers": []})],
        ..Default::default()
    });
    let out = host(&tmp).run(Path::new("read.js"), &i).unwrap();
    assert_eq!(out.vars["values"], json!(["1", "2"]));
    assert_eq!(out.vars["version"], json!("HTTP/2"));
    assert_eq!(out.vars["cookie"], json!("sid"));
    assert_eq!(out.vars["total"], json!(397));
    assert_eq!(out.vars["redirect"], json!(302));
    assert_eq!(out.vars["bytes"], json!([0, 1, 2, 255]));
    assert_eq!(out.vars["sent"], json!("hi"));
    assert_eq!(out.vars["canEdit"], json!("undefined"));
    assert!(out.request.is_none());
}

#[test]
fn hooks_run_other_files_and_decide_what_runs_next() {
    let tmp = project(&[
        (
            "loop.js",
            r#"
            export function before({ hurl, vars, skip }) {
                const ids = [];
                for (const id of [1, 2]) {
                    const r = hurl.run("items.hurl", { vars: { id }, key: id });
                    ids.push(r.captures.id);
                    if (r.step("get").status !== "passed") throw new Error("step");
                }
                vars.set("ids", ids.join(","));
                try { hurl.run("broken.hurl"); } catch (e) { vars.set("error", e.message); }
                skip("done looping");
                hurl.stop("no more");
            }"#,
        ),
        (
            "handler.js",
            r#"export function onError({ event }) {
                return event.attempt < 2 ? { action: "retry", vars: { n: event.attempt } } : "skip";
            }"#,
        ),
    ]);
    let calls = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
    let seen = calls.clone();
    let runner: hurl_script::RunFn = std::sync::Arc::new(move |req: &str| {
        let req: serde_json::Value = serde_json::from_str(req).unwrap();
        seen.lock().unwrap().push(req.clone());
        if req["file"] == "broken.hurl" {
            return Err("no such file".into());
        }
        Ok(json!({
            "exitCode": 0,
            "captures": {"id": req["vars"]["id"]},
            "steps": [{"index": 1, "name": "get", "status": "passed", "captures": {}}],
        })
        .to_string())
    });
    let out = host(&tmp)
        .run_with(Path::new("loop.js"), &input(Phase::Before), Some(runner))
        .unwrap();
    assert_eq!(out.vars["ids"], json!("1,2"));
    assert_eq!(
        out.vars["error"],
        json!("hurl.run(\"broken.hurl\"): no such file")
    );
    assert_eq!(out.skip.as_deref(), Some("done looping"));
    assert_eq!(out.stop.as_deref(), Some("no more"));
    let calls = calls.lock().unwrap();
    assert_eq!(calls.len(), 3);
    assert_eq!(calls[1]["key"], json!(2));

    let mut i = input(Phase::Error);
    i.event = Some(json!({"kind": "assertFailed", "attempt": 1}));
    let out = host(&tmp).run(Path::new("handler.js"), &i).unwrap();
    assert_eq!(
        out.decision,
        Some(json!({"action": "retry", "vars": {"n": 1}}))
    );
    i.event = Some(json!({"kind": "assertFailed", "attempt": 2}));
    let out = host(&tmp).run(Path::new("handler.js"), &i).unwrap();
    assert_eq!(out.decision, Some(json!({"action": "skip"})));
}

#[test]
fn skip_works_only_before_and_hurl_run_needs_a_runner() {
    let tmp = project(&[
        ("late.js", r#"export function after({ skip }) { skip(); }"#),
        (
            "run.js",
            r#"export function before({ hurl }) { hurl.run("x.hurl"); }"#,
        ),
    ]);
    let err = host(&tmp)
        .run(Path::new("late.js"), &input(Phase::After))
        .unwrap_err();
    assert!(format!("{err:#}").contains("only works in a @before or @onError script"));
    let err = host(&tmp)
        .run(Path::new("run.js"), &input(Phase::Before))
        .unwrap_err();
    assert!(format!("{err:#}").contains("hurl.run() is not available here"));
}

#[test]
fn a_project_runs_hooks_it_inherits_from_the_workspace() {
    // The workspace's scripts, with a helper module next to the hook.
    let ws = project(&[
        ("util.js", "export const who = () => 'ws';"),
        (
            "stamp.js",
            r#"import { who } from "./util.js";
            export function before({ vars }) { vars.set("by", who()); }"#,
        ),
    ]);
    let own = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(own.path().join(".hurl/scripts")).unwrap();
    let host = ScriptHost::new(own.path().join(".hurl/scripts"))
        .with_inherited_dirs(vec![ws.path().join(".hurl/scripts")]);
    let out = host
        .run(Path::new("stamp.js"), &input(Phase::Before))
        .unwrap();
    assert_eq!(out.vars["by"], json!("ws"));
    let err = host
        .run(Path::new("missing.js"), &input(Phase::Before))
        .unwrap_err();
    assert!(err.to_string().contains("workspace levels above"), "{err}");
}

#[test]
fn plain_scripts_run_top_to_bottom_with_the_context_in_scope() {
    let tmp = project(&[
        ("util.js", "export const sign = (s) => `sig-${s.length}`;"),
        (
            "auth.js",
            "// Signs the request.\nimport { sign } from \"./util.js\";\nconst token = secrets.get(\"token\");\nrequest.headers.set(\"Authorization\", sign(token));\nvars.set(\"where\", `${vars.get(\"host\")} ${request.method} ${profile}`);\n",
        ),
        (
            "check.js",
            "const body = response.json();\nvars.set(\"first\", body.users[0].id);\ntest(\"status is 200\", () => expect(response.status).toBe(200));\ntest(\"later\", async () => { await null; expect(body.users).toHaveLength(2); });\n",
        ),
        // Names of its own, even ones that shadow the context's.
        ("shadow.js", "const vars = 1;\nconst request = vars + 1;\nconsole.log(`r=${request}`);\n"),
    ]);
    let out = host(&tmp)
        .run(Path::new("auth.js"), &input(Phase::Before))
        .unwrap();
    assert_eq!(out.vars["where"], json!("http://x GET dev"));
    let edits = serde_json::to_value(&out.request).unwrap();
    assert!(edits.to_string().contains("sig-6"), "{edits}");

    let mut i = input(Phase::After);
    i.response = Some(ResponseInfo {
        status: 200,
        body: Some(r#"{"users":[{"id":7}]}"#.into()),
        ..Default::default()
    });
    let out = host(&tmp).run(Path::new("check.js"), &i).unwrap();
    assert_eq!(out.vars["first"], json!(7));
    let results: Vec<_> = out
        .tests
        .iter()
        .map(|t| (t.name.as_str(), t.passed))
        .collect();
    assert_eq!(results, vec![("status is 200", true), ("later", false)]);

    let out = host(&tmp)
        .run(Path::new("shadow.js"), &input(Phase::Before))
        .unwrap();
    assert_eq!(out.logs[0].message, "r=2");
}

#[test]
fn plain_scripts_report_errors_at_their_own_lines() {
    let tmp = project(&[
        ("bad.js", "const a = 1;\n\nnull.x;\n"),
        ("early.js", "const s = response.status;\n"),
        ("first.js", "null.x;\n"),
    ]);
    let err = format!(
        "{:#}",
        host(&tmp)
            .run(Path::new("bad.js"), &input(Phase::Before))
            .unwrap_err()
    );
    assert!(err.contains("bad.js:3"), "{err}");
    let err = format!(
        "{:#}",
        host(&tmp)
            .run(Path::new("first.js"), &input(Phase::Before))
            .unwrap_err()
    );
    assert!(err.contains("first.js:1"), "{err}");
    let err = format!(
        "{:#}",
        host(&tmp)
            .run(Path::new("early.js"), &input(Phase::Before))
            .unwrap_err()
    );
    assert!(
        err.contains("`response` is only set in @after and @onError scripts"),
        "{err}"
    );
}

#[test]
fn plain_on_error_scripts_decide_with_retry_skip_and_abort() {
    let tmp = project(&[
        (
            "retry.js",
            "if (event.canRetry) retry({ vars: { n: event.attempt } });\n",
        ),
        (
            "give_up.js",
            "if (event.status === 503) skip(\"down\");\nelse abort(\"broken\");\n",
        ),
        ("nothing.js", "console.log(event.kind);\n"),
        ("wrong.js", "retry();\n"),
    ]);
    let mut i = input(Phase::Error);
    i.event = Some(json!({"kind": "assertFailed", "attempt": 1, "canRetry": true, "status": 503}));
    let out = host(&tmp).run(Path::new("retry.js"), &i).unwrap();
    assert_eq!(
        out.decision,
        Some(json!({"action": "retry", "vars": {"n": 1}}))
    );
    let out = host(&tmp).run(Path::new("give_up.js"), &i).unwrap();
    assert_eq!(
        out.decision,
        Some(json!({"action": "skip", "reason": "down"}))
    );
    i.event = Some(json!({"kind": "httpError", "attempt": 1, "canRetry": false}));
    let out = host(&tmp).run(Path::new("give_up.js"), &i).unwrap();
    assert_eq!(
        out.decision,
        Some(json!({"action": "abort", "reason": "broken"}))
    );
    let out = host(&tmp).run(Path::new("nothing.js"), &i).unwrap();
    assert_eq!(out.decision, Some(json!({"action": "continue"})));
    let err = format!(
        "{:#}",
        host(&tmp)
            .run(Path::new("wrong.js"), &input(Phase::Before))
            .unwrap_err()
    );
    assert!(
        err.contains("retry() only works in an @onError script"),
        "{err}"
    );
}

#[test]
fn module_scripts_still_work_and_say_how_to_fix_a_missing_phase() {
    let tmp = project(&[(
        "only_after.js",
        "export function after({ retry }) { return typeof retry; }",
    )]);
    let err = format!(
        "{:#}",
        host(&tmp)
            .run(Path::new("only_after.js"), &input(Phase::Before))
            .unwrap_err()
    );
    assert!(err.contains("(it exports after())"), "{err}");
    assert!(err.contains("plain code with no exports"), "{err}");
}

#[test]
fn plain_scripts_survive_odd_but_valid_code() {
    let tmp = project(&[
        ("u.js", "export const u = 7;"),
        ("d.json", "{\"d\": 1}"),
        // var and function declarations may reuse the context's names.
        ("shadow_var.js", "var request = 1;\nfunction test() { return 2; }\nvars.set(\"r\", request + test());\n"),
        // A byte order mark from a Windows editor doesn't turn a module into a plain script.
        ("bom.js", "\u{feff}export function before({ vars }) { vars.set(\"r\", \"module\"); }\n"),
        // `export` inside a template literal, a string or a property is not an export.
        ("words.js", "const s = `\nexport ${\"export\"}\n`;\nconst o = { export: 1 };\nvars.set(\"r\", s.length + o.export);\n"),
        // Import attributes and comments in a multi-line import.
        ("imports.js", "import data from \"./d.json\" with { type: \"json\" };\nimport {\n  // the helper\n  u,\n} from \"./u.js\" // trailing\nvars.set(\"r\", data.d + u);\n"),
        ("early_return.js", "vars.set(\"r\", 1);\nif (true) return;\nvars.set(\"r\", 2);\n"),
        // In a @before script there is no response yet: it is undefined, as in a module.
        ("maybe.js", "vars.set(\"r\", response ? \"after\" : \"before\");\n"),
        ("crlf.js", "const a = 1;\r\nvars.set(\"r\", a);\r\n"),
    ]);
    let run = |name: &str| {
        host(&tmp)
            .run(Path::new(name), &input(Phase::Before))
            .unwrap_or_else(|e| panic!("{name}: {e:#}"))
            .vars["r"]
            .clone()
    };
    assert_eq!(run("shadow_var.js"), json!(3));
    assert_eq!(run("bom.js"), json!("module"));
    assert_eq!(run("words.js"), json!(16));
    assert_eq!(run("imports.js"), json!(8));
    assert_eq!(run("early_return.js"), json!(1));
    assert_eq!(run("maybe.js"), json!("before"));
    assert_eq!(run("crlf.js"), json!(1));
}

#[test]
fn a_module_using_plain_names_is_told_why() {
    let tmp = project(&[(
        "half.js",
        "export function before() {\n  vars.set(\"a\", 1);\n}\n",
    )]);
    let err = format!(
        "{:#}",
        host(&tmp)
            .run(Path::new("half.js"), &input(Phase::Before))
            .unwrap_err()
    );
    assert!(err.contains("export function before({ vars })"), "{err}");
}

#[test]
fn hooks_hash_sign_and_encode_with_standard_apis() {
    let tmp = project(&[(
        "sign.js",
        r#"
        // A plain script: the standard globals and hurl's helpers, as in docs/guide/scripts.md.
        const enc = new TextEncoder();
        const hex = (buf) => [...new Uint8Array(buf)].map((b) => b.toString(16).padStart(2, "0")).join("");
        vars.set("digest", hex(await crypto.subtle.digest("SHA-256", enc.encode("abc"))));
        const key = await crypto.subtle.importKey("raw", enc.encode("Jefe"), { name: "HMAC", hash: "SHA-256" }, false, ["sign", "verify"]);
        const sig = await crypto.subtle.sign("HMAC", key, enc.encode("what do ya want for nothing?"));
        vars.set("hmac", hex(sig));
        vars.set("verified", await crypto.subtle.verify("HMAC", key, sig, enc.encode("what do ya want for nothing?")));
        vars.set("forged", await crypto.subtle.verify("HMAC", key, sig, enc.encode("something else")));
        vars.set("keyInfo", `${key.type} ${key.algorithm.name} ${key.algorithm.hash.name} ${key.extractable} ${key instanceof CryptoKey}`);
        vars.set("export", await crypto.subtle.exportKey("raw", key).then(() => "exported", (e) => e.name));
        vars.set("helperHex", hurl.hmac("sha256", "Jefe", "what do ya want for nothing?"));
        vars.set("helperB64", hurl.hmac("SHA-256", secrets.get("token"), "msg", "base64"));
        vars.set("helperB64url", hurl.hash("sha1", "abc", "base64url"));
        vars.set("hashBytes", hurl.hash("SHA-512", new Uint8Array([1, 2, 3]), "bytes").length);
        vars.set("btoa", btoa("hello"));
        vars.set("atob", atob("aGVsbG8="));
        vars.set("utf8", new TextDecoder().decode(enc.encode("héllo ✓")));
        let fatal = "accepted";
        try { new TextDecoder("utf-8", { fatal: true }).decode(new Uint8Array([0xff])); } catch (e) { fatal = e.name; }
        vars.set("fatal", fatal);
        vars.set("uuid", /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/.test(crypto.randomUUID()));
        const r = crypto.getRandomValues(new Uint32Array(4));
        vars.set("random", r.some((x) => x !== 0));
        vars.set("strData", await crypto.subtle.digest("SHA-256", "abc").then(() => "ok", (e) => e.name));
        vars.set("md5", await crypto.subtle.digest("MD5", enc.encode("x")).then(() => "ok", (e) => e.name));
        vars.set("aes", await crypto.subtle.encrypt({ name: "AES-GCM" }, key, enc.encode("x")).then(() => "ok", (e) => e.message));
        let badHash = "ok";
        try { hurl.hash("md5", "x"); } catch (e) { badHash = e.message; }
        vars.set("badHash", badHash);
        let noKey = "ok";
        try { hurl.hmac("sha256", secrets.get("missing"), "x"); } catch (e) { noKey = e.message; }
        vars.set("noKey", noKey);
        "#,
    )]);
    let out = host(&tmp)
        .run(Path::new("sign.js"), &input(Phase::Before))
        .unwrap();
    let v = |k: &str| out.vars[k].clone();
    assert_eq!(
        v("digest"),
        json!("ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad")
    );
    let rfc4231 = json!("5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843");
    assert_eq!(v("hmac"), rfc4231);
    assert_eq!(v("helperHex"), rfc4231);
    assert_eq!(v("verified"), json!(true));
    assert_eq!(v("forged"), json!(false));
    assert_eq!(v("keyInfo"), json!("secret HMAC SHA-256 false true"));
    assert_eq!(v("export"), json!("InvalidAccessError"));
    // printf msg | openssl dgst -sha256 -hmac s3cret -binary | base64
    assert_eq!(
        v("helperB64"),
        json!("ntryCwmbnA4bUmp1udcRFvZv45EquKcosOlKm1+9HAw=")
    );
    assert_eq!(v("helperB64url"), json!("qZk-NkcGgWq6PiVxeFDCbJzQ2J0"));
    assert_eq!(v("hashBytes"), json!(64));
    assert_eq!(v("btoa"), json!("aGVsbG8="));
    assert_eq!(v("atob"), json!("hello"));
    assert_eq!(v("utf8"), json!("héllo ✓"));
    assert_eq!(v("fatal"), json!("TypeError"));
    assert_eq!(v("uuid"), json!(true));
    assert_eq!(v("random"), json!(true));
    assert_eq!(v("strData"), json!("TypeError"));
    assert_eq!(v("md5"), json!("NotSupportedError"));
    assert!(
        v("aes")
            .as_str()
            .unwrap()
            .contains("not available in hooks"),
        "{}",
        v("aes")
    );
    assert!(
        v("badHash").as_str().unwrap().contains("unsupported hash"),
        "{}",
        v("badHash")
    );
    assert_eq!(
        v("noKey"),
        json!("hurl.hmac key is undefined (is the secret set?)")
    );
}

#[test]
fn a_failed_test_says_which_line_of_the_script_failed() {
    let tmp = project(&[
        (
            "lines.js",
            "export async function after({ test, expect }) {\n    await test(\"a\", () => {\n        expect(1).toBe(2);\n    });\n    await test(\"b\", () => {\n        throw \"no stack\";\n    });\n}\n",
        ),
        (
            "plain.js",
            "const x = 1;\n\ntest(\"p\", () => expect(x).toBe(3));\n",
        ),
    ]);
    let out = host(&tmp)
        .run(Path::new("lines.js"), &input(Phase::After))
        .unwrap();
    let lines: Vec<_> = out
        .tests
        .iter()
        .map(|t| (t.name.as_str(), t.line))
        .collect();
    assert_eq!(lines, vec![("a", Some(3)), ("b", Some(5))]);
    let out = host(&tmp)
        .run(Path::new("plain.js"), &input(Phase::After))
        .unwrap();
    assert_eq!(out.tests[0].line, Some(3), "{:?}", out.tests);
}

#[test]
fn hooks_have_url_timers_and_structured_clone() {
    let tmp = project(&[(
        "std.js",
        r##"
        const u = new URL("https://ada:pw@Api.example.com:8443/v1/orders?b=2&a=x%20y&b=3#top");
        vars.set("parts", [u.origin, u.host, u.hostname, u.port, u.pathname, u.search, u.hash, u.username].join(" "));
        vars.set("params", [u.searchParams.get("a"), u.searchParams.getAll("b").join("+"), String(u.searchParams.get("zz"))]);
        u.searchParams.set("b", "é&");
        u.searchParams.append("c", 1);
        vars.set("edited", u.href);
        u.search = "?only=1";
        vars.set("followed", [...u.searchParams].map((p) => p.join("=")).join("&"));
        u.pathname = "/v2";
        u.port = "";
        vars.set("json", JSON.stringify({ u }));
        vars.set("relative", new URL("../b?x=1", "http://h/a/c/d").toString());
        vars.set("can", [URL.canParse("nope"), URL.canParse("http://x"), URL.parse("nope") === null]);
        let bad;
        try { new URL("{{host}}/x"); } catch (e) { bad = `${e.name}: ${e.message}`; }
        vars.set("bad", bad);
        const p = new URLSearchParams({ q: "a b", n: 5 });
        p.delete("n"); p.append("z", "1"); p.append("q", "2"); p.sort();
        vars.set("query", `${p} ${p.size} ${p.has("q", "2")} ${new URLSearchParams([["k", "v"]])} ${new URLSearchParams("?m=1")}`);

        const order = [];
        await new Promise((done) => setTimeout(done, 30));
        order.push("awaited");
        const never = setTimeout(() => order.push("cancelled"), 5);
        clearTimeout(never);
        let n = 0;
        const each = setInterval(() => { if (++n === 3) clearInterval(each); vars.set("ticks", n); }, 5);
        // Not awaited: the hook still ends after it.
        setTimeout((what) => { order.push(what); vars.set("order", order); }, 40, "late");
        const copy = structuredClone({ a: [1, { b: 2 }] });
        copy.a[1].b = 3;
        vars.set("copy", copy);
        "##,
    ), (
        "throws.js",
        "console.log('before it broke', secrets.get('token'));\ntest('fine', () => {});\nsetTimeout(() => null.y, 5);\n",
    ), (
        "forever.js",
        "console.log('looping');\nsetInterval(() => {}, 5);\n",
    ), (
        "waits.js",
        "console.log('waiting');\nsetTimeout(() => {}, 60_000);\n",
    )]);
    let run = |script: &str, ms: u64| {
        host(&tmp)
            .with_timeout(Duration::from_millis(ms))
            .run(Path::new(script), &input(Phase::Before))
    };
    let out = run("std.js", 5000).unwrap();
    let v = |k: &str| out.vars[k].clone();
    assert_eq!(
        v("parts"),
        json!("https://api.example.com:8443 api.example.com:8443 api.example.com 8443 /v1/orders ?b=2&a=x%20y&b=3 #top ada")
    );
    assert_eq!(v("params"), json!(["x y", "2+3", "null"]));
    assert_eq!(
        v("edited"),
        json!("https://ada:pw@api.example.com:8443/v1/orders?b=%C3%A9%26&a=x+y&c=1#top")
    );
    assert_eq!(v("followed"), json!("only=1"));
    assert_eq!(
        v("json"),
        json!(r##"{"u":"https://ada:pw@api.example.com/v2?only=1#top"}"##)
    );
    assert_eq!(v("relative"), json!("http://h/a/b?x=1"));
    assert_eq!(v("can"), json!([false, true, true]));
    assert_eq!(
        v("bad"),
        json!("TypeError: Invalid URL: \"{{host}}/x\" (its first {{variable}} has no value yet)")
    );
    assert_eq!(v("query"), json!("q=a+b&q=2&z=1 3 true k=v m=1"));
    assert_eq!(v("order"), json!(["awaited", "late"]));
    assert_eq!(v("ticks"), json!(3));
    assert_eq!(v("copy"), json!({"a": [1, {"b": 3}]}));

    // A hook that fails keeps what it logged, with secrets masked.
    let err = run("throws.js", 5000).unwrap_err();
    assert!(format!("{err:#}").contains("TypeError"), "{err:#}");
    let partial = &err
        .downcast_ref::<hurl_script::HookFailure>()
        .unwrap()
        .partial;
    assert_eq!(partial.logs[0].message, "before it broke ***");
    assert_eq!(partial.tests.len(), 1);

    let err = run("forever.js", 300).unwrap_err();
    assert!(format!("{err:#}").contains("scripts.timeoutMs"), "{err:#}");
    let partial = &err
        .downcast_ref::<hurl_script::HookFailure>()
        .unwrap()
        .partial;
    assert_eq!(partial.logs[0].message, "looping");

    // The limit also ends a wait, when none of the hook's code runs.
    let start = std::time::Instant::now();
    let err = run("waits.js", 300).unwrap_err();
    assert!(start.elapsed() < Duration::from_secs(30));
    assert!(format!("{err:#}").contains("scripts.timeoutMs"), "{err:#}");
    let partial = &err
        .downcast_ref::<hurl_script::HookFailure>()
        .unwrap()
        .partial;
    assert_eq!(partial.logs[0].message, "waiting");
}
