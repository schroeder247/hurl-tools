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
    let r = c.request("launch", json!({"program": file, "cwd": root}), &mut events);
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
        output.contains("check.js: test 'status' failed"),
        "{output}"
    );
    assert!(!events.iter().any(|e| e["event"] == "terminated"));

    // A step past the end ends the session.
    c.request("next", json!({"threadId": 1}), &mut events);
    assert_eq!(c.read()["event"], "terminated");

    drop(c);
    let _ = child.wait();
}
