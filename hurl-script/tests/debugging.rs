//! A Chrome DevTools Protocol client attaches to a hook, stops at a breakpoint, reads a
//! local variable and resumes: what VS Code's JavaScript debugger does.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use hurl_script::{DebugTarget, Debugging, HookInput, Phase, RequestInfo, ScriptHost};
use serde_json::{json, Value};
use tungstenite::Message;

fn input() -> HookInput {
    HookInput {
        phase: Phase::Before,
        request: RequestInfo {
            file: "api.hurl".into(),
            index: 1,
            line: 3,
            method: "GET".into(),
            url: "http://x/users".into(),
            ..Default::default()
        },
        response: None,
        vars: BTreeMap::from([("host".to_string(), json!("http://x"))]),
        secrets: BTreeMap::new(),
        profile: None,
        steps: vec![],
        project: Default::default(),
        workspace: None,
        run: Default::default(),
        cookies: vec![],
        env: Default::default(),
        event: None,
    }
}

/// A debugger session running on its own thread: (paused line, value of sig).
type Session = std::thread::JoinHandle<(u64, String)>;

/// Attaches, breaks on line 3 of sign.js, evaluates `sig` there and resumes.
/// Returns (paused line, value of sig).
fn debug_session(url: &str) -> (u64, String) {
    let (mut ws, _) = tungstenite::connect(url).unwrap();
    let mut id = 0;
    let mut send = |ws: &mut tungstenite::WebSocket<_>, method: &str, params: Value| {
        id += 1;
        let msg = json!({"id": id, "method": method, "params": params}).to_string();
        ws.send(Message::text(msg)).unwrap();
    };
    send(&mut ws, "Runtime.enable", json!({}));
    send(&mut ws, "Debugger.enable", json!({}));
    send(
        &mut ws,
        "Debugger.setBreakpointByUrl",
        json!({"lineNumber": 2, "urlRegex": "sign\\.js$"}),
    );
    send(&mut ws, "Runtime.runIfWaitingForDebugger", json!({}));

    let mut line = 0;
    let mut value = String::new();
    loop {
        let msg = match ws.read() {
            Ok(Message::Text(t)) => serde_json::from_str::<Value>(&t).unwrap(),
            Ok(_) => continue,
            Err(_) => break,
        };
        if msg["method"] == "Debugger.paused" {
            let frame = &msg["params"]["callFrames"][0];
            line = frame["location"]["lineNumber"].as_u64().unwrap();
            let frame_id = frame["callFrameId"].clone();
            send(
                &mut ws,
                "Debugger.evaluateOnCallFrame",
                json!({"callFrameId": frame_id, "expression": "sig"}),
            );
        } else if msg["result"]["result"]["value"].is_string() {
            value = msg["result"]["result"]["value"]
                .as_str()
                .unwrap()
                .to_string();
            send(&mut ws, "Debugger.resume", json!({}));
        }
    }
    (line, value)
}

#[test]
fn a_debugger_stops_at_a_breakpoint_in_a_hook() {
    let tmp = tempfile::tempdir().unwrap();
    let scripts = tmp.path().join(".hurl/scripts");
    std::fs::create_dir_all(&scripts).unwrap();
    std::fs::write(
        scripts.join("sign.js"),
        "export function before({ vars }) {\n  const sig = 'signed-' + vars.get('host');\n  vars.set('sig', sig);\n}\n",
    )
    .unwrap();

    let seen: Arc<Mutex<Option<Session>>> = Arc::default();
    let targets: Arc<Mutex<Vec<DebugTarget>>> = Arc::default();
    let (seen2, targets2) = (seen.clone(), targets.clone());
    let host = ScriptHost::new(&scripts)
        .with_timeout(Duration::from_millis(200))
        .with_debugging(Debugging {
            on_wait: Arc::new(move |t: &DebugTarget| {
                targets2.lock().unwrap().push(t.clone());
                let url = t.ws_url.clone();
                *seen2.lock().unwrap() = Some(std::thread::spawn(move || debug_session(&url)));
            }),
            attach_timeout: Duration::from_secs(10),
        });

    let out = host.run("sign.js".as_ref(), &input()).unwrap();
    assert_eq!(out.vars["sig"], json!("signed-http://x"));

    let (line, value) = seen.lock().unwrap().take().unwrap().join().unwrap();
    assert_eq!(line, 2, "paused on the breakpoint line (0-based)");
    assert_eq!(value, "signed-http://x");
    let t = &targets.lock().unwrap()[0];
    assert_eq!(t.script, "sign.js");
    assert!(t.ws_url.starts_with("ws://127.0.0.1:"));
}

/// Breaks on the first line of plain.js and steps twice: the lines it paused on.
fn step_session(url: &str) -> Vec<u64> {
    let (mut ws, _) = tungstenite::connect(url).unwrap();
    let mut id = 0;
    let mut send = |ws: &mut tungstenite::WebSocket<_>, method: &str, params: Value| {
        id += 1;
        let msg = json!({"id": id, "method": method, "params": params}).to_string();
        ws.send(Message::text(msg)).unwrap();
    };
    send(&mut ws, "Debugger.enable", json!({}));
    send(
        &mut ws,
        "Debugger.setBreakpointByUrl",
        json!({"lineNumber": 0, "urlRegex": "plain\\.js$"}),
    );
    send(&mut ws, "Runtime.runIfWaitingForDebugger", json!({}));
    let mut lines = Vec::new();
    while let Ok(msg) = ws.read() {
        let Message::Text(t) = msg else { continue };
        let msg = serde_json::from_str::<Value>(&t).unwrap();
        if msg["method"] == "Debugger.paused" {
            let at = &msg["params"]["callFrames"][0]["location"]["lineNumber"];
            lines.push(at.as_u64().unwrap());
            let next = if lines.len() < 3 {
                "Debugger.stepOver"
            } else {
                "Debugger.resume"
            };
            send(&mut ws, next, json!({}));
        }
    }
    lines
}

#[test]
fn stepping_from_the_first_line_of_a_plain_script_stays_in_it() {
    let tmp = tempfile::tempdir().unwrap();
    let scripts = tmp.path().join(".hurl/scripts");
    std::fs::create_dir_all(&scripts).unwrap();
    std::fs::write(
        scripts.join("plain.js"),
        "vars.set('a', 1);\nvars.set('b', 2);\nvars.set('c', 3);\n",
    )
    .unwrap();
    let seen: Arc<Mutex<Option<std::thread::JoinHandle<Vec<u64>>>>> = Arc::default();
    let seen2 = seen.clone();
    let host = ScriptHost::new(&scripts)
        .with_timeout(Duration::from_millis(200))
        .with_debugging(Debugging {
            on_wait: Arc::new(move |t: &DebugTarget| {
                let url = t.ws_url.clone();
                *seen2.lock().unwrap() = Some(std::thread::spawn(move || step_session(&url)));
            }),
            attach_timeout: Duration::from_secs(10),
        });
    let out = host.run("plain.js".as_ref(), &input()).unwrap();
    assert_eq!(out.vars["c"], json!(3));
    let lines = seen.lock().unwrap().take().unwrap().join().unwrap();
    assert_eq!(lines, vec![0, 1, 2]);
}

#[test]
fn a_hook_runs_when_no_debugger_attaches() {
    let tmp = tempfile::tempdir().unwrap();
    let scripts = tmp.path().join(".hurl/scripts");
    std::fs::create_dir_all(&scripts).unwrap();
    std::fs::write(
        scripts.join("sign.js"),
        "export function before({ vars }) { vars.set('sig', 'x'); }\n",
    )
    .unwrap();
    let host = ScriptHost::new(&scripts).with_debugging(Debugging {
        on_wait: Arc::new(|_| {}),
        attach_timeout: Duration::from_millis(50),
    });
    let out = host.run("sign.js".as_ref(), &input()).unwrap();
    assert_eq!(out.vars["sig"], json!("x"));
}
