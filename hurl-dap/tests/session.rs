#![cfg(feature = "scripts")]
//! Drives the debug adapter binary over stdio against a local server.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::process::{ChildStdin, ChildStdout, Command, Stdio};
use std::thread;

/// Answers every request with JSON holding a token and the raw request head.
fn serve() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut buf = [0u8; 8192];
            let n = stream.read(&mut buf).unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..n]).to_lowercase();
            let body = json!({"token": "abc", "request": head}).to_string();
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nSet-Cookie: sid=s1\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    port
}

struct Client {
    stdin: ChildStdin,
    stdout: BufReader<ChildStdout>,
    seq: i64,
}

impl Client {
    fn send(&mut self, command: &str, arguments: Value) -> i64 {
        self.seq += 1;
        let msg =
            json!({"seq": self.seq, "type": "request", "command": command, "arguments": arguments})
                .to_string();
        write!(self.stdin, "Content-Length: {}\r\n\r\n{}", msg.len(), msg).unwrap();
        self.stdin.flush().unwrap();
        self.seq
    }

    fn read(&mut self) -> Value {
        let mut len = 0;
        loop {
            let mut line = String::new();
            assert!(
                self.stdout.read_line(&mut line).unwrap() > 0,
                "adapter closed stdout"
            );
            let line = line.trim();
            if line.is_empty() {
                break;
            }
            if let Some(v) = line.strip_prefix("Content-Length:") {
                len = v.trim().parse().unwrap();
            }
        }
        let mut buf = vec![0; len];
        self.stdout.read_exact(&mut buf).unwrap();
        serde_json::from_slice(&buf).expect("adapter wrote invalid JSON on stdout")
    }

    /// Sends a request and returns its response, collecting the events before it.
    fn request(&mut self, command: &str, arguments: Value, events: &mut Vec<Value>) -> Value {
        let seq = self.send(command, arguments);
        loop {
            let msg = self.read();
            if msg["type"] == "response" && msg["request_seq"] == seq {
                return msg;
            }
            events.push(msg);
        }
    }

    fn variables(&mut self, reference: i64, events: &mut Vec<Value>) -> Vec<Value> {
        let r = self.request(
            "variables",
            json!({"variablesReference": reference}),
            events,
        );
        r["body"]["variables"]
            .as_array()
            .cloned()
            .unwrap_or_default()
    }
}

#[test]
fn steps_carry_captures_cookies_and_hooks() {
    let port = serve();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join(".hurl/scripts")).unwrap();
    std::fs::write(
        root.join(".hurl/scripts/sign.js"),
        "export function before({ vars }) {\n  vars.set('sig', vars.get('token') + '-signed');\n  console.log('signed');\n}\n",
    )
    .unwrap();
    std::fs::write(
        root.join(".hurl/scripts/check.js"),
        "export function after({ response, test, expect }) {\n  test('status', () => expect(response.status).toBe(201));\n}\n",
    )
    .unwrap();
    let file = root.join("flow.hurl");
    std::fs::write(
        &file,
        format!(
            "GET http://127.0.0.1:{port}/login\nHTTP 200\n[Captures]\ntoken: jsonpath \"$.token\"\n\n# @before sign.js\n# @after check.js\nGET http://127.0.0.1:{port}/data\nx-token: {{{{token}}}}\nx-sig: {{{{sig}}}}\nHTTP 200\n"
        ),
    )
    .unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_hurl-dap"))
        .env("HURL_SECRET_api_key", "k3y-not-in-output")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut c = Client {
        stdin: child.stdin.take().unwrap(),
        stdout: BufReader::new(child.stdout.take().unwrap()),
        seq: 0,
    };
    let mut events = Vec::new();
    c.request("initialize", json!({"adapterID": "hurl"}), &mut events);
    let r = c.request(
        "launch",
        json!({"program": file, "cwd": root, "stopOnEntry": true}),
        &mut events,
    );
    assert_eq!(r["success"], true, "{r}");
    c.request("configurationDone", json!({}), &mut events);

    // Step over the login request.
    c.request("next", json!({"threadId": 1}), &mut events);
    let captured = c.variables(1, &mut events);
    assert!(
        captured
            .iter()
            .any(|v| v["name"] == "token" && v["value"] == "abc"),
        "{captured:?}"
    );

    // Step over the scripted request.
    c.request("next", json!({"threadId": 1}), &mut events);
    let body = c.variables(4, &mut events);
    let request = body
        .iter()
        .find(|v| v["name"] == "request")
        .and_then(|v| v["value"].as_str())
        .unwrap_or_default()
        .to_string();
    assert!(request.contains("x-token: abc"), "{request}");
    assert!(request.contains("x-sig: abc-sig"), "{request}");
    assert!(request.contains("cookie: sid=s1"), "{request}");

    let output: String = events
        .iter()
        .filter(|e| e["event"] == "output")
        .map(|e| e["body"]["output"].as_str().unwrap_or_default().to_string())
        .collect();
    assert!(output.contains("[sign.js] signed"), "{output}");
    assert!(
        output.contains("check.js:2: test 'status' failed"),
        "{output}"
    );
    assert!(!events.iter().any(|e| e["event"] == "terminated"));

    // A step past the end ends the session.
    c.request("next", json!({"threadId": 1}), &mut events);
    assert_eq!(c.read()["event"], "terminated");

    drop(c);
    let _ = child.wait();
}

/// Plays VS Code's JavaScript debugger: attaches over the inspector protocol, breaks on
/// line 2 (0-based) of the hook, reads `sig` there and resumes.
fn js_debugger(url: String) -> std::thread::JoinHandle<(u64, String)> {
    thread::spawn(move || {
        let (mut ws, _) = tungstenite::connect(url.as_str()).unwrap();
        let mut id = 0;
        let mut send = |ws: &mut tungstenite::WebSocket<_>, method: &str, params: Value| {
            id += 1;
            let msg = json!({"id": id, "method": method, "params": params}).to_string();
            ws.send(tungstenite::Message::text(msg)).unwrap();
        };
        send(&mut ws, "Debugger.enable", json!({}));
        send(
            &mut ws,
            "Debugger.setBreakpointByUrl",
            json!({"lineNumber": 2, "urlRegex": "sign\\.js$"}),
        );
        send(&mut ws, "Runtime.runIfWaitingForDebugger", json!({}));
        let (mut line, mut value) = (0, String::new());
        while let Ok(msg) = ws.read() {
            let tungstenite::Message::Text(t) = msg else {
                continue;
            };
            let msg: Value = serde_json::from_str(&t).unwrap();
            if msg["method"] == "Debugger.paused" {
                let frame = &msg["params"]["callFrames"][0];
                line = frame["location"]["lineNumber"].as_u64().unwrap();
                let frame_id = frame["callFrameId"].clone();
                send(
                    &mut ws,
                    "Debugger.evaluateOnCallFrame",
                    json!({"callFrameId": frame_id, "expression": "sig"}),
                );
            } else if let Some(v) = msg["result"]["result"]["value"].as_str() {
                value = v.to_string();
                send(&mut ws, "Debugger.resume", json!({}));
            }
        }
        (line, value)
    })
}

#[test]
fn hooks_can_be_debugged_as_child_sessions() {
    debug_hook(false);
}

#[test]
fn hooks_can_be_announced_with_an_event() {
    debug_hook(true);
}

fn debug_hook(as_event: bool) {
    let port = serve();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join(".hurl/scripts")).unwrap();
    std::fs::write(
        root.join(".hurl/scripts/sign.js"),
        "export function before({ vars }) {\n  const sig = 'signed-' + vars.get('token');\n  vars.set('sig', sig);\n}\n",
    )
    .unwrap();
    let file = root.join("flow.hurl");
    std::fs::write(
        &file,
        format!(
            "# @before sign.js\nGET http://127.0.0.1:{port}/data\nx-sig: {{{{sig}}}}\nHTTP 200\n"
        ),
    )
    .unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_hurl-dap"))
        .env("HURL_VARIABLE_token", "abc")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut c = Client {
        stdin: child.stdin.take().unwrap(),
        stdout: BufReader::new(child.stdout.take().unwrap()),
        seq: 0,
    };
    let mut events = Vec::new();
    c.request(
        "initialize",
        json!({"adapterID": "hurl", "supportsStartDebuggingRequest": true}),
        &mut events,
    );
    let mode = if as_event { "event" } else { "request" };
    c.request(
        "launch",
        json!({"program": file, "cwd": root, "scriptDebugging": mode, "stopOnEntry": true}),
        &mut events,
    );
    c.request("configurationDone", json!({}), &mut events);

    // Stepping over the request first asks the client to debug its hook.
    let seq = c.send("next", json!({"threadId": 1}));
    let mut debugger = None;
    loop {
        let msg = c.read();
        if as_event && msg["type"] == "event" && msg["event"] == "hurlScriptDebug" {
            assert_eq!(msg["body"]["name"], "sign.js before()");
            debugger = Some(js_debugger(
                msg["body"]["websocketAddress"]
                    .as_str()
                    .unwrap()
                    .to_string(),
            ));
        } else if !as_event && msg["type"] == "request" && msg["command"] == "startDebugging" {
            let config = &msg["arguments"]["configuration"];
            assert_eq!(msg["arguments"]["request"], "attach");
            assert_eq!(config["type"], "pwa-node");
            assert_eq!(config["name"], "sign.js before()");
            debugger = Some(js_debugger(
                config["websocketAddress"].as_str().unwrap().to_string(),
            ));
            // The client answers; the adapter ignores the answer.
            let answer = json!({"seq": 99, "type": "response", "request_seq": msg["seq"], "success": true, "command": "startDebugging"}).to_string();
            write!(
                c.stdin,
                "Content-Length: {}\r\n\r\n{}",
                answer.len(),
                answer
            )
            .unwrap();
            c.stdin.flush().unwrap();
        } else if msg["type"] == "response" && msg["request_seq"] == seq {
            break;
        }
    }
    let (line, value) = debugger
        .expect("startDebugging was requested")
        .join()
        .unwrap();
    assert_eq!(line, 2);
    assert_eq!(value, "signed-abc");

    // The hook's variable reached the request.
    let body = c.variables(4, &mut events);
    let request = body
        .iter()
        .find(|v| v["name"] == "request")
        .and_then(|v| v["value"].as_str())
        .unwrap_or_default()
        .to_string();
    assert!(request.contains("x-sig: signed-abc"), "{request}");
    drop(c);
    let _ = child.wait();
}

#[test]
fn runs_to_a_breakpoint_on_a_hooked_request_without_stopping_on_entry() {
    let port = serve();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join(".hurl/scripts")).unwrap();
    std::fs::write(
        root.join(".hurl/scripts/sign.js"),
        "export function before({ vars }) { vars.set('sig', 's'); }\n",
    )
    .unwrap();
    let file = root.join("flow.hurl");
    // Request 2 starts at its hook comment (line 4).
    std::fs::write(
        &file,
        format!(
            "GET http://127.0.0.1:{port}/one\nHTTP 200\n\n# @before sign.js\nGET http://127.0.0.1:{port}/two\nHTTP 200\n\nGET http://127.0.0.1:{port}/three\nHTTP 200\n"
        ),
    )
    .unwrap();
    let mut child = Command::new(env!("CARGO_BIN_EXE_hurl-dap"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut c = Client {
        stdin: child.stdin.take().unwrap(),
        stdout: BufReader::new(child.stdout.take().unwrap()),
        seq: 0,
    };
    let mut events = Vec::new();
    c.request("initialize", json!({"adapterID": "hurl"}), &mut events);
    c.request(
        "launch",
        json!({"program": file, "cwd": root, "debugScripts": false}),
        &mut events,
    );
    // A breakpoint on the hook comment of request 2.
    let r = c.request(
        "setBreakpoints",
        json!({"source": {"path": file}, "breakpoints": [{"line": 4}]}),
        &mut events,
    );
    assert_eq!(r["body"]["breakpoints"][0]["verified"], true);
    // VS Code also sends the hook script's breakpoints to this adapter. Line 1 of
    // sign.js must not count as line 1 of flow.hurl, nor replace its breakpoints.
    let r = c.request(
        "setBreakpoints",
        json!({"source": {"path": root.join(".hurl/scripts/sign.js")}, "breakpoints": [{"line": 1}]}),
        &mut events,
    );
    assert_eq!(r["body"]["breakpoints"][0]["verified"], false);
    events.clear();
    c.request("configurationDone", json!({}), &mut events);
    // Request 1 ran without pausing on entry; the session pauses before request 2.
    let stopped = loop {
        let e = events
            .iter()
            .find(|e| e["event"] == "stopped" || e["event"] == "terminated")
            .cloned();
        if let Some(e) = e {
            break e;
        }
        events.push(c.read());
    };
    assert_eq!(stopped["event"], "stopped", "{events:?}");
    assert_eq!(stopped["body"]["reason"], "breakpoint");
    let frames = c.request("stackTrace", json!({"threadId": 1}), &mut events);
    assert_eq!(frames["body"]["stackFrames"][0]["line"], 5, "{frames}");

    // Continue runs requests 2 and 3 to the end.
    events.clear();
    c.request("continue", json!({"threadId": 1}), &mut events);
    let end = loop {
        if let Some(e) = events
            .iter()
            .find(|e| e["event"] == "terminated" || e["event"] == "stopped")
        {
            break e.clone();
        }
        events.push(c.read());
    };
    assert_eq!(end["event"], "terminated", "{events:?}");
    let _ = child.kill();
    let _ = child.wait();
}

/// `.env` files read as runs read them (`export NAME=`), and Hurl's errors reach the Debug
/// Console: the adapter's own standard error is shown nowhere.
#[test]
fn env_files_read_like_runs_and_hurl_errors_reach_the_console() {
    let port = serve();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join(".hurl")).unwrap();
    std::fs::write(
        root.join(".hurl/.env"),
        format!("export host=http://127.0.0.1:{port}\nname='Ada L'\n"),
    )
    .unwrap();
    let file = root.join("env.hurl");
    std::fs::write(
        &file,
        "GET {{host}}/a\nx-name: {{name}}\nHTTP 200\n\nGET {{host}}/b\nx-u: {{undefined_here}}\nHTTP 200\n",
    )
    .unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_hurl-dap"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut c = Client {
        stdin: child.stdin.take().unwrap(),
        stdout: BufReader::new(child.stdout.take().unwrap()),
        seq: 0,
    };
    let mut events = Vec::new();
    c.request("initialize", json!({"adapterID": "hurl"}), &mut events);
    let r = c.request(
        "launch",
        json!({"program": file, "cwd": root, "stopOnEntry": true}),
        &mut events,
    );
    assert_eq!(r["success"], true, "{r}");
    c.request("configurationDone", json!({}), &mut events);

    // The first request runs with `export host=` and the single-quoted value.
    c.request("next", json!({"threadId": 1}), &mut events);
    let body = c.variables(4, &mut events);
    let request = body
        .iter()
        .find(|v| v["name"] == "request")
        .and_then(|v| v["value"].as_str())
        .unwrap_or_default()
        .to_string();
    assert!(request.contains("x-name: ada l"), "{request}");

    // The second fails on an undefined variable: Hurl's message is in the console.
    events.clear();
    c.request("next", json!({"threadId": 1}), &mut events);
    loop {
        if events
            .iter()
            .any(|e| e["event"] == "terminated" || e["event"] == "stopped")
        {
            break;
        }
        events.push(c.read());
    }
    let output: String = events
        .iter()
        .filter(|e| e["event"] == "output")
        .map(|e| e["body"]["output"].as_str().unwrap_or_default().to_string())
        .collect();
    assert!(output.contains("undefined_here"), "{output}");

    drop(c);
    let _ = child.wait();
}

/// A project in a fresh folder: `files` by path relative to it.
fn project(files: &[(&str, String)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in files {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    dir
}

/// Starts the adapter and launches `flow.hurl` of the project at `root`, with `extra`
/// launch options.
fn launch(
    root: &std::path::Path,
    extra: Value,
    env: &[(&str, &str)],
) -> (std::process::Child, Client) {
    let mut child = Command::new(env!("CARGO_BIN_EXE_hurl-dap"))
        .envs(env.iter().copied())
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut c = Client {
        stdin: child.stdin.take().unwrap(),
        stdout: BufReader::new(child.stdout.take().unwrap()),
        seq: 0,
    };
    let mut events = Vec::new();
    c.request("initialize", json!({"adapterID": "hurl"}), &mut events);
    let mut args = json!({"program": root.join("flow.hurl"), "cwd": root});
    for (k, v) in extra.as_object().unwrap() {
        args[k] = v.clone();
    }
    let r = c.request("launch", args, &mut events);
    assert_eq!(r["success"], true, "{r}");
    c.request("configurationDone", json!({}), &mut events);
    (child, c)
}

impl Client {
    /// Reads until the event `name`, which it returns after the events before it.
    fn until(&mut self, name: &str) -> Vec<Value> {
        let mut seen = Vec::new();
        loop {
            seen.push(self.read());
            if seen.last().unwrap()["event"] == name {
                return seen;
            }
        }
    }

    fn evaluate(&mut self, expression: &str) -> Value {
        self.request(
            "evaluate",
            json!({"expression": expression, "context": "watch"}),
            &mut Vec::new(),
        )
    }
}

fn output(events: &[Value]) -> String {
    events
        .iter()
        .filter(|e| e["event"] == "output")
        .map(|e| e["body"]["output"].as_str().unwrap_or_default())
        .collect()
}

const FAILING_ASSERT: &str = "GET {{host}}/a\nHTTP 200\n[Asserts]\njsonpath \"$.token\" == \"xyz\"\n\nGET {{host}}/b\nHTTP 200\n[Captures]\nlast: jsonpath \"$.token\"\n";

/// A failed assert pauses on its request, with the reason, and the request after it is not
/// sent, as in a run.
#[test]
fn a_failed_assert_pauses_on_its_request() {
    let port = serve();
    let dir = project(&[
        (".hurl/.env", format!("host=http://127.0.0.1:{port}\n")),
        ("flow.hurl", FAILING_ASSERT.to_string()),
    ]);
    let (mut child, mut c) = launch(dir.path(), json!({}), &[]);
    let events = c.until("stopped");
    let stopped = events.last().unwrap();
    assert_eq!(stopped["body"]["reason"], "exception", "{stopped}");
    let text = stopped["body"]["text"].as_str().unwrap_or_default();
    assert!(text.contains("xyz") && text.contains("abc"), "{stopped}");
    let console = output(&events);
    assert_eq!(
        console.matches("xyz").count(),
        2,
        "once in the assert, once as the expected value: {console}"
    );

    // Still there to look at: the response, on the failed request.
    assert_eq!(c.evaluate("$.token")["body"]["result"], "\"abc\"");
    let trace = c.request("stackTrace", json!({"threadId": 1}), &mut Vec::new());
    assert_eq!(trace["body"]["stackFrames"][0]["line"], 1);

    c.request("continue", json!({"threadId": 1}), &mut Vec::new());
    c.until("terminated");
    drop(c);
    let _ = child.wait();
}

/// `hurl.stop()` in a hook ends the file without calling the request failed.
#[test]
fn a_hook_that_stops_the_file_is_not_a_failure() {
    let port = serve();
    let dir = project(&[
        (
            ".hurl/scripts/enough.js",
            "export function after({ hurl }) {\n  hurl.stop('seen enough');\n}\n".to_string(),
        ),
        (
            "flow.hurl",
            format!("# @after enough.js\nGET http://127.0.0.1:{port}/a\nHTTP 200\n\nGET http://127.0.0.1:{port}/b\nHTTP 200\n"),
        ),
    ]);
    let (mut child, mut c) = launch(dir.path(), json!({}), &[]);
    let events = c.until("stopped");
    let text = events.last().unwrap()["body"]["text"].to_string();
    assert!(text.contains("seen enough"), "{events:?}");
    assert!(!format!("{events:?}").contains("failed"), "{events:?}");
    drop(c);
    let _ = child.wait();
}

/// `continueOnError` in settings keeps the file going past a failed assert.
#[test]
fn continue_on_error_goes_past_a_failed_assert() {
    let port = serve();
    let dir = project(&[
        (".hurl/.env", format!("host=http://127.0.0.1:{port}\n")),
        (
            ".hurl/settings.json",
            r#"{"run": {"continueOnError": true}}"#.to_string(),
        ),
        ("flow.hurl", FAILING_ASSERT.to_string()),
    ]);
    let (mut child, mut c) = launch(dir.path(), json!({}), &[]);
    let events = c.until("terminated");
    assert!(
        !events.iter().any(|e| e["event"] == "stopped"),
        "{events:?}"
    );
    assert!(
        output(&events).contains("xyz"),
        "the failure is still reported"
    );
    drop(c);
    let _ = child.wait();
}

const JAR: &str = "# Netscape HTTP Cookie File\n127.0.0.1\tFALSE\t/\tFALSE\t0\tearlier\tlogin\n";

/// Settings and profile options reach debugged requests, as they reach a run's.
#[test]
fn settings_and_launch_options_apply_as_in_a_run() {
    let port = serve();
    let dir = project(&[
        (
            ".hurl/.env",
            format!("host=http://127.0.0.1:{port}\nname=project\n"),
        ),
        ("extra.env", "name=launch\n".to_string()),
        (".hurl/cache/cookies.txt", JAR.to_string()),
        (
            ".hurl/settings.json",
            json!({
                "http": {"headers": ["x-common: yes"], "userAgent": "team-agent"},
                "variables": {"secrets": {"pin": "s3cr3t-pin"}}
            })
            .to_string(),
        ),
        (
            "flow.hurl",
            "GET {{host}}/a\nx-pin: {{pin}}\nx-name: {{name}}\nHTTP 200\n".to_string(),
        ),
    ]);
    let (mut child, mut c) = launch(
        dir.path(),
        json!({"stopOnEntry": true, "envFile": "extra.env"}),
        &[],
    );
    c.request("next", json!({"threadId": 1}), &mut Vec::new());
    let request = c.evaluate("$.request")["body"]["result"].to_string();
    for sent in [
        "x-common: yes",
        "user-agent: team-agent",
        "x-pin: s3cr3t-pin",
        "x-name: launch",
        "earlier=login",
    ] {
        assert!(request.contains(sent), "{sent} missing in {request}");
    }
    let jar = std::fs::read_to_string(dir.path().join(".hurl/cache/cookies.txt")).unwrap();
    assert_eq!(jar, JAR, "debugging leaves the saved cookies alone");
    drop(c);
    let _ = child.wait();
}

/// A debugged request gets the captures and cookies of runs with the same profile only.
#[test]
fn captures_and_cookies_come_from_runs_with_the_same_profile() {
    let port = serve();
    let dir = project(&[
        (".hurl/.env", format!("host=http://127.0.0.1:{port}\n")),
        (".hurl/.env.cache", "token=\"plain\"\n".to_string()),
        (".hurl/.env.cache.dev", "token=\"dev\"\n".to_string()),
        (
            ".hurl/cache/cookies.dev.txt",
            JAR.replace("earlier", "dev-cookie"),
        ),
        (".hurl/cache/cookies.txt", JAR.to_string()),
        (
            ".hurl/settings.json",
            json!({"profiles": {"dev": {}, "prod": {}}}).to_string(),
        ),
        (
            "flow.hurl",
            "GET {{host}}/a\nx-t: {{token}}\nHTTP 200\n".to_string(),
        ),
    ]);
    for (options, token) in [
        (json!({"stopOnEntry": true}), "plain"),
        (json!({"stopOnEntry": true, "profile": "dev"}), "dev"),
        (json!({"stopOnEntry": true, "profile": "prod"}), ""),
    ] {
        let (mut child, mut c) = launch(dir.path(), options, &[]);
        let r = c.evaluate("{{token}}");
        let result = r["body"]["result"].as_str().unwrap_or_default();
        if token.is_empty() {
            assert!(!result.contains("dev") && !result.contains("plain"), "{r}");
        } else {
            assert!(result.contains(token), "{r}");
            c.request("next", json!({"threadId": 1}), &mut Vec::new());
            let sent = c.evaluate("$.request")["body"]["result"].to_string();
            assert_eq!(sent.contains("dev-cookie"), token == "dev", "{sent}");
            assert_eq!(sent.contains("earlier"), token == "plain", "{sent}");
        }
        drop(c);
        let _ = child.wait();
    }
}

/// Project variables show in their own scope and evaluate by name or template, secrets
/// masked; objects from Watch expand.
#[test]
fn variables_show_and_evaluate() {
    let port = serve();
    let host = format!("http://127.0.0.1:{port}");
    let dir = project(&[
        (".hurl/.env", format!("host={host}\ntoken=old\n")),
        (
            "flow.hurl",
            "GET {{host}}/a\nx-key: {{api_key}}\nHTTP 200\n[Captures]\ntoken: jsonpath \"$.token\"\n".to_string(),
        ),
    ]);
    let (mut child, mut c) = launch(
        dir.path(),
        json!({"stopOnEntry": true}),
        &[("HURL_SECRET_api_key", "k3y-value")],
    );
    let mut events = Vec::new();
    let value = |vars: &[Value], name: &str| {
        vars.iter()
            .find(|v| v["name"] == name)
            .map(|v| v["value"].clone())
    };

    // Before the first request.
    let scopes = c.request("scopes", json!({"frameId": 1}), &mut events);
    let reference = scopes["body"]["scopes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["name"] == "Project Variables")
        .and_then(|s| s["variablesReference"].as_i64())
        .expect("the scope is listed");
    let vars = c.variables(reference, &mut events);
    assert_eq!(value(&vars, "host"), Some(json!(host)));
    assert_eq!(value(&vars, "token"), Some(json!("old")));
    assert_eq!(value(&vars, "api_key"), Some(json!("••••••")));
    assert_eq!(c.evaluate("status")["success"], false);

    c.request("next", json!({"threadId": 1}), &mut events);
    let vars = c.variables(reference, &mut events);
    assert_eq!(value(&vars, "token"), None, "the capture took its place");
    for (expression, expected) in [
        ("host", host.as_str()),
        ("{{ host }}", host.as_str()),
        ("token", "abc"),
        (
            "GET {{host}}/users/{{token}}",
            &format!("GET {host}/users/abc"),
        ),
        ("api_key", "••••••"),
        ("Bearer {{api_key}}", "Bearer ••••••"),
        ("status", "200"),
        (" $.token ", "\"abc\""),
    ] {
        assert_eq!(
            c.evaluate(expression)["body"]["result"],
            expected,
            "{expression}"
        );
    }
    for unknown in ["nope", "{{nope}}"] {
        let r = c.evaluate(unknown);
        assert_eq!(r["success"], false);
        assert!(r["message"].as_str().unwrap().contains("'nope'"), "{r}");
    }

    let whole = c.evaluate("$");
    let children = c.variables(
        whole["body"]["variablesReference"].as_i64().unwrap(),
        &mut events,
    );
    assert_eq!(value(&children, "token"), Some(json!("\"abc\"")));
    let several = c.evaluate("$.*");
    let children = c.variables(
        several["body"]["variablesReference"].as_i64().unwrap(),
        &mut events,
    );
    assert_eq!(children.len(), 2, "{children:?}");
    assert_eq!(c.evaluate("$.token")["body"]["variablesReference"], 0);
    drop(c);
    let _ = child.wait();
}

/// Stop (and Restart, which stops first) works while a request is waiting for its answer.
#[test]
fn stop_works_while_a_request_runs() {
    // Accepts connections and never answers.
    let silent = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = silent.local_addr().unwrap().port();
    for command in ["terminate", "disconnect"] {
        let dir = project(&[(
            "flow.hurl",
            format!("GET http://127.0.0.1:{port}/slow\nHTTP 200\n"),
        )]);
        let (mut child, mut c) = launch(dir.path(), json!({}), &[]);
        let _connection = silent.accept().unwrap();
        let started = std::time::Instant::now();
        let r = c.request(command, json!({"restart": true}), &mut Vec::new());
        assert_eq!(r["success"], true, "{r}");
        c.until("terminated");
        assert!(child.wait().unwrap().success());
        assert!(started.elapsed().as_secs() < 5, "{:?}", started.elapsed());
    }
}

/// Pause takes effect before the next request.
#[test]
fn pause_stops_before_the_next_request() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let dir = project(&[(
        "flow.hurl",
        format!(
            "GET http://127.0.0.1:{port}/1\nHTTP 200\n\nGET http://127.0.0.1:{port}/2\nHTTP 200\n"
        ),
    )]);
    let (mut child, mut c) = launch(dir.path(), json!({}), &[]);
    let (mut first, _) = listener.accept().unwrap();
    let r = c.request("pause", json!({"threadId": 1}), &mut Vec::new());
    assert_eq!(r["success"], true, "{r}");
    let mut buf = [0u8; 4096];
    let _ = first.read(&mut buf);
    first
        .write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
        .unwrap();
    drop(first);
    let stopped = c.until("stopped").pop().unwrap();
    assert_eq!(stopped["body"]["reason"], "pause", "{stopped}");
    let trace = c.request("stackTrace", json!({"threadId": 1}), &mut Vec::new());
    assert_eq!(trace["body"]["stackFrames"][0]["line"], 4);
    c.request("disconnect", json!({}), &mut Vec::new());
    drop(c);
    let _ = child.wait();
}

#[test]
fn a_failed_assert_pauses_with_its_reason() {
    let port = serve();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join(".hurl")).unwrap();
    let file = root.join("assert.hurl");
    std::fs::write(
        &file,
        format!(
            "GET http://127.0.0.1:{port}/a\nHTTP 200\n[Asserts]\njsonpath \"$.token\" == \"nope\"\n\nGET http://127.0.0.1:{port}/b\nHTTP 200\n"
        ),
    )
    .unwrap();

    let mut child = Command::new(env!("CARGO_BIN_EXE_hurl-dap"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut c = Client {
        stdin: child.stdin.take().unwrap(),
        stdout: BufReader::new(child.stdout.take().unwrap()),
        seq: 0,
    };
    let mut events = Vec::new();
    c.request("initialize", json!({"adapterID": "hurl"}), &mut events);
    c.request(
        "launch",
        json!({"program": file, "cwd": root, "stopOnEntry": true}),
        &mut events,
    );
    c.request("configurationDone", json!({}), &mut events);
    while !events.iter().any(|e| e["event"] == "stopped") {
        events.push(c.read());
    }

    // Stepping over the request with the failed assert pauses on it, as an exception.
    events.clear();
    c.request("next", json!({"threadId": 1}), &mut events);
    while !events
        .iter()
        .any(|e| e["event"] == "stopped" || e["event"] == "terminated")
    {
        events.push(c.read());
    }
    let stopped = events
        .iter()
        .find(|e| e["event"] == "stopped")
        .unwrap_or_else(|| panic!("no stop: {events:?}"));
    assert_eq!(stopped["body"]["reason"], "exception", "{stopped}");
    let text = stopped["body"]["description"].as_str().unwrap_or_default();
    assert!(
        text.contains("Request 1 failed") && text.contains("nope"),
        "{text}"
    );
    let info = c.request("exceptionInfo", json!({"threadId": 1}), &mut events);
    assert_eq!(info["success"], true, "{info}");
    assert!(
        info["body"]["description"]
            .as_str()
            .unwrap_or_default()
            .contains("nope"),
        "{info}"
    );
    // Hurl's error is in the console once.
    let output: String = events
        .iter()
        .filter(|e| e["event"] == "output")
        .map(|e| e["body"]["output"].as_str().unwrap_or_default().to_string())
        .collect();
    assert_eq!(output.matches("Assert failure").count(), 1, "{output}");

    // The next step ends the session: the second request never runs.
    events.clear();
    c.request("next", json!({"threadId": 1}), &mut events);
    while !events.iter().any(|e| e["event"] == "terminated") {
        events.push(c.read());
    }

    drop(c);
    let _ = child.wait();
}
