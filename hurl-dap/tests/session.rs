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
