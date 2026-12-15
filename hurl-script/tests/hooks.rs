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
        },
        response: None,
        vars: BTreeMap::from([("host".to_string(), json!("http://x"))]),
        secrets: BTreeMap::from([("token".to_string(), "s3cret".to_string())]),
        profile: Some("dev".into()),
        steps: vec![],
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
            ("has two users", false)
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
    assert!(err.contains("timed out"), "{err}");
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
        }),
        from_cache: true,
    }];
    let out = host(&tmp).run(Path::new("use.js"), &i).unwrap();
    assert_eq!(out.vars["token"], json!("abc"));
    assert_eq!(out.vars["user"], json!(42));
    assert_eq!(out.vars["type"], json!("application/json"));
    assert_eq!(out.vars["cached"], json!(true));
    assert_eq!(out.vars["missing"], json!(true));
}
