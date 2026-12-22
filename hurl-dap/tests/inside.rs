#![cfg(feature = "scripts")]
//! Stepping inside a request, the Debug Console as a prompt, and saving from it, over
//! stdio against a local server.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Mutex};
use std::time::Duration;

struct Server {
    port: u16,
    /// Heads and bodies of the requests that came in.
    seen: Arc<Mutex<Vec<String>>>,
}

impl Server {
    fn count(&self, start: &str) -> usize {
        let seen = self.seen.lock().unwrap();
        seen.iter().filter(|r| r.starts_with(start)).count()
    }

    fn last(&self) -> String {
        self.seen
            .lock()
            .unwrap()
            .last()
            .cloned()
            .unwrap_or_default()
    }
}

/// `/login`, `/items`, `/redir` (to `/items`), `/flaky` (fails twice), `/slow`; anything
/// else answers with the request it got.
fn serve() -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::<String>::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let log = log.clone();
            std::thread::spawn(move || {
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let (mut head, mut length) = (String::new(), 0);
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 || line.trim().is_empty() {
                        break;
                    }
                    let lower = line.to_lowercase();
                    if let Some(n) = lower.strip_prefix("content-length:") {
                        length = n.trim().parse().unwrap_or(0);
                    }
                    head.push_str(&line);
                }
                let mut body = vec![0; length];
                let _ = reader.read_exact(&mut body);
                let request = format!("{head}\n{}", String::from_utf8_lossy(&body));
                let path = head.split(' ').nth(1).unwrap_or("").to_string();
                let nth = {
                    let mut log = log.lock().unwrap();
                    log.push(request.clone());
                    let start = format!("GET {path} ");
                    log.iter().filter(|r| r.starts_with(&start)).count()
                };
                let mut status = "200 OK";
                let mut extra = "";
                let answer = match path.as_str() {
                    "/login" => {
                        extra = "Set-Cookie: sid=s1\r\n";
                        json!({"token": "abc", "user": {"id": 7}})
                    }
                    "/items" => json!({"items": [{"id": 1, "name": "a"}, {"id": 2, "name": "b"}]}),
                    "/redir" => {
                        status = "302 Found";
                        extra = "Location: /items\r\n";
                        json!({})
                    }
                    "/flaky" if nth < 3 => {
                        status = "500 Oops";
                        json!({})
                    }
                    "/slow" => {
                        std::thread::sleep(Duration::from_secs(20));
                        json!({})
                    }
                    _ => json!({"request": request}),
                }
                .to_string();
                let _ = write!(
                    stream,
                    "HTTP/1.1 {status}\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                    answer.len()
                );
            });
        }
    });
    Server { port, seen }
}

/// A debug session, as an editor has one.
struct Session {
    child: Child,
    stdin: ChildStdin,
    messages: Receiver<Value>,
    seq: i64,
    events: Vec<Value>,
    file: PathBuf,
    _dir: tempfile::TempDir,
}

impl Drop for Session {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Session {
    /// Starts debugging `flow` (its `{{host}}` is `server`), with breakpoints given as
    /// lines or whole objects. Returns once it is stopped.
    fn start(server: &Server, flow: &str, scripts: &[(&str, &str)], breakpoints: Value) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        std::fs::create_dir_all(root.join(".hurl/scripts")).unwrap();
        std::fs::write(
            root.join(".hurl/.env"),
            format!("host=http://127.0.0.1:{}\n", server.port),
        )
        .unwrap();
        for (name, text) in scripts {
            std::fs::write(root.join(".hurl/scripts").join(name), text).unwrap();
        }
        let file = root.join("flow.hurl");
        std::fs::write(&file, flow).unwrap();
        let mut child = Command::new(env!("CARGO_BIN_EXE_hurl-dap"))
            .env("HURL_SECRET_api_key", "k3y-secret")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let mut stdout = BufReader::new(child.stdout.take().unwrap());
        let (tx, messages) = channel();
        std::thread::spawn(move || loop {
            let mut length = 0;
            loop {
                let mut line = String::new();
                if stdout.read_line(&mut line).unwrap_or(0) == 0 {
                    return;
                }
                match line.trim().strip_prefix("Content-Length:") {
                    Some(n) => length = n.trim().parse().unwrap(),
                    None if line.trim().is_empty() => break,
                    None => {}
                }
            }
            let mut body = vec![0; length];
            if stdout.read_exact(&mut body).is_err() {
                return;
            }
            let message = serde_json::from_slice(&body).expect("JSON on stdout");
            if tx.send(message).is_err() {
                return;
            }
        });
        let mut s = Session {
            stdin: child.stdin.take().unwrap(),
            child,
            messages,
            seq: 0,
            events: Vec::new(),
            file,
            _dir: dir,
        };
        s.ok("initialize", json!({"supportsInvalidatedEvent": true}));
        let stop = breakpoints.is_null();
        s.ok(
            "launch",
            json!({"program": s.file, "cwd": root, "stopOnEntry": stop}),
        );
        s.breakpoints(breakpoints);
        s.ok("configurationDone", json!({}));
        s.wait("stopped");
        s
    }

    fn breakpoints(&mut self, breakpoints: Value) {
        let list: Vec<Value> = breakpoints
            .as_array()
            .into_iter()
            .flatten()
            .map(|b| match b.as_u64() {
                Some(line) => json!({"line": line}),
                None => b.clone(),
            })
            .collect();
        let path = self.file.clone();
        self.ok(
            "setBreakpoints",
            json!({"source": {"path": path}, "breakpoints": list}),
        );
    }

    fn send(&mut self, command: &str, arguments: Value) -> i64 {
        self.seq += 1;
        let text =
            json!({"seq": self.seq, "type": "request", "command": command, "arguments": arguments})
                .to_string();
        write!(self.stdin, "Content-Length: {}\r\n\r\n{text}", text.len()).unwrap();
        self.stdin.flush().unwrap();
        self.seq
    }

    fn read(&mut self) -> Value {
        self.messages
            .recv_timeout(Duration::from_secs(15))
            .expect("a message from the adapter")
    }

    fn request(&mut self, command: &str, arguments: Value) -> Value {
        let seq = self.send(command, arguments);
        loop {
            let m = self.read();
            if m["type"] == "response" && m["request_seq"] == seq {
                return m;
            }
            self.events.push(m);
        }
    }

    fn ok(&mut self, command: &str, arguments: Value) -> Value {
        let r = self.request(command, arguments);
        assert_eq!(r["success"], true, "{r}");
        r["body"].clone()
    }

    /// Waits for an event and forgets those up to it.
    fn wait(&mut self, event: &str) -> Value {
        loop {
            if let Some(i) = self.events.iter().position(|e| e["event"] == event) {
                let found = self.events.drain(..=i).next_back().unwrap();
                return found["body"].clone();
            }
            let m = self.read();
            self.events.push(m);
        }
    }

    /// Steps or continues, and returns the frame it stops at: `name line:column-end`.
    fn go(&mut self, command: &str) -> String {
        self.ok(command, json!({"threadId": 1}));
        self.wait("stopped");
        self.top()
    }

    fn top(&mut self) -> String {
        let f = self.ok("stackTrace", json!({"threadId": 1}))["stackFrames"][0].clone();
        let mut at = format!("{} {}", f["name"].as_str().unwrap(), f["line"]);
        if !f["endColumn"].is_null() {
            at += &format!(":{}-{}", f["column"], f["endColumn"]);
        }
        at
    }

    /// The variables of a scope: name and value.
    fn scope(&mut self, name: &str) -> Vec<(String, String, i64)> {
        let frame = self.ok("stackTrace", json!({}))["stackFrames"][0]["id"].clone();
        let scopes = self.ok("scopes", json!({ "frameId": frame }));
        let scopes = scopes["scopes"].as_array().unwrap().clone();
        let scope = scopes
            .iter()
            .find(|s| s["name"] == name)
            .unwrap_or_else(|| panic!("no scope {name}: {scopes:?}"));
        self.expand(scope["variablesReference"].as_i64().unwrap())
    }

    fn expand(&mut self, reference: i64) -> Vec<(String, String, i64)> {
        let body = self.ok("variables", json!({ "variablesReference": reference }));
        let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
        body["variables"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| {
                let reference = v["variablesReference"].as_i64().unwrap();
                (text(&v["name"]), text(&v["value"]), reference)
            })
            .collect()
    }

    /// A variable's value by its path in a scope: `["Request", "headers", "X-Sig"]`.
    fn value(&mut self, path: &[&str]) -> String {
        let mut list = self.scope(path[0]);
        let mut value = String::new();
        for name in &path[1..] {
            let Some(found) = list.iter().find(|v| v.0 == *name).cloned() else {
                panic!("no {name} in {list:?}");
            };
            value = found.1;
            if found.2 > 0 {
                list = self.expand(found.2);
            }
        }
        value
    }

    /// Changes a request field while it is ready to be sent.
    fn set(&mut self, group: Option<&str>, name: &str, value: &str) -> Value {
        let reference = match group {
            None => 7,
            Some(g) => {
                let list = self.scope("Request");
                list.iter().find(|v| v.0 == g).unwrap().2
            }
        };
        self.request(
            "setVariable",
            json!({"variablesReference": reference, "name": name, "value": value}),
        )
    }

    fn set_in(&mut self, scope: &str, name: &str, value: &str) -> Value {
        let scopes = self.request("scopes", json!({"frameId": 1}));
        let scopes = scopes["body"]["scopes"].as_array().unwrap().clone();
        let found = scopes.iter().find(|s| s["name"] == scope).unwrap();
        self.request(
            "setVariable",
            json!({"variablesReference": found["variablesReference"], "name": name, "value": value}),
        )
    }

    fn evaluate(&mut self, expression: &str, context: &str) -> Result<String, String> {
        let r = self.request(
            "evaluate",
            json!({"expression": expression, "context": context}),
        );
        match r["success"] == true {
            true => Ok(r["body"]["result"].as_str().unwrap().to_string()),
            false => Err(r["message"].as_str().unwrap().to_string()),
        }
    }

    fn repl(&mut self, text: &str) -> String {
        self.evaluate(text, "repl")
            .unwrap_or_else(|e| panic!("{text}: {e}"))
    }

    /// The Debug Console's text since the last stop that was waited for.
    fn output(&self) -> String {
        self.events
            .iter()
            .filter_map(|e| e["body"]["output"].as_str())
            .collect()
    }

    fn text(&self) -> String {
        std::fs::read_to_string(&self.file).unwrap()
    }
}

const FLOW: &str = "GET {{host}}/login
HTTP 200
[Captures]
token: jsonpath \"$.token\"

# @before sign.js
# @after sign.js
POST {{host}}/echo
X-Sig: {{sig}}
X-Key: {{api_key}}
{\"id\": 1}
HTTP 200
[Asserts]
jsonpath \"$.request\" replace \"echo\" \"moved\" contains \"moved\"

GET {{host}}/after
X-Token: {{token}}
HTTP 200
";

const SIGN: (&str, &str) = (
    "sign.js",
    "export function before({ vars }) { console.log('signing'); vars.set('sig', vars.get('token') + '-signed'); }\nexport function after({ vars }) { vars.set('seen', true); }\n",
);

#[test]
fn stepping_in_follows_the_data_down_the_pipe() {
    let server = serve();
    let mut s = Session::start(&server, FLOW, &[SIGN], Value::Null);

    assert_eq!(s.go("stepIn"), "Ready to send 1");
    assert_eq!(server.count("GET /login"), 0, "it is not sent yet");
    assert_eq!(s.go("stepIn"), "Response 200 2");
    assert_eq!(server.count("GET /login"), 1);
    assert_eq!(s.go("stepIn"), "Capture token 4");
    assert_eq!(s.value(&["Evaluation", "token"]), "\"abc\"");

    // The capture flows into the next request, by way of its hook.
    assert_eq!(s.go("next"), "Entry 2: POST {{host}}/echo 8");
    let used = s.scope("Used by This Request");
    assert!(used.iter().any(|v| v.0 == "sig" && v.1 == "(not set)"));
    assert!(used
        .iter()
        .any(|v| v.0 == "host" && v.1.ends_with("(.hurl/.env)")));
    assert_eq!(s.go("stepIn"), "before hook sign.js 6");
    s.events.clear();
    s.ok("stepIn", json!({}));
    let mut seen = String::new();
    while !seen.contains("sign.js set sig") {
        let m = s.read();
        seen += m["body"]["output"].as_str().unwrap_or("");
        s.events.push(m);
    }
    s.wait("stopped");
    assert!(
        seen.contains("[sign.js] signing"),
        "logs show as hooks run: {seen}"
    );
    assert_eq!(s.top(), "Ready to send 8");
    assert_eq!(
        s.value(&["Used by This Request", "sig"]),
        "abc-signed  (set by sign.js)"
    );
    assert_eq!(s.value(&["Request", "headers", "X-Sig"]), "abc-signed");
    assert_eq!(s.value(&["Request", "headers", "X-Key"]), "••••••");
    assert_eq!(s.value(&["Request", "body"]), "{\"id\": 1}");
    assert_eq!(s.go("stepIn"), "Response 200 12");
    assert_eq!(s.value(&["Wire", "POST /echo", "Server"]), "127.0.0.1");

    // An assert, filter by filter.
    let title = "Assert jsonpath \"$.request\" replace \"echo\" \"moved\" contains \"moved\" 14";
    assert_eq!(s.go("stepIn"), title);
    assert_eq!(s.go("stepIn"), "jsonpath \"$.request\" 14:1-21");
    assert!(s
        .value(&["Evaluation", "jsonpath \"$.request\""])
        .contains("/echo"));
    assert_eq!(
        s.scope("Evaluation").len(),
        1,
        "later filters didn't run yet"
    );
    assert_eq!(s.go("stepIn"), "replace \"echo\" \"moved\" 14:22-44");
    let filtered = s.value(&["Evaluation", "replace \"echo\" \"moved\""]);
    assert!(filtered.contains("/moved"), "{filtered}");
    assert_eq!(s.go("stepIn"), "contains \"moved\" 14:45-61");
    assert_eq!(s.value(&["Evaluation", "contains \"moved\""]), "passed");
    assert_eq!(s.go("stepIn"), "after hook sign.js 7");
    // Out of the request: what is left of it runs.
    assert_eq!(
        s.go("stepOut"),
        "Entry 3: GET {{host}}/after 15".replace("15", "16")
    );
    assert_eq!(s.value(&["Captured Variables", "seen"]), "true");
}

#[test]
fn the_final_request_can_be_changed_before_it_is_sent() {
    let server = serve();
    let mut s = Session::start(&server, FLOW, &[SIGN], json!([8]));
    s.go("stepIn");
    assert_eq!(s.go("stepIn"), "Ready to send 8");
    let r = s.set(Some("headers"), "X-Sig", "{{token}}-mine");
    assert_eq!(r["body"]["value"], "abc-mine", "{r}");
    let r = s.set(None, "url", "{{host}}/echo2");
    assert_eq!(r["success"], true, "{r}");
    assert_eq!(s.set(None, "body", "{\"id\": 2}")["success"], true);
    assert_eq!(s.set(None, "method", "PUT")["success"], true);
    // What can't be sent is refused, and a secret's dots never go out.
    assert_eq!(s.set(None, "url", "nonsense")["success"], false);
    assert_eq!(s.set(Some("headers"), "X-Key", "a••••••")["success"], false);
    assert_eq!(s.set(Some("headers"), "X-Sig", "a\nb: c")["success"], false);
    assert_eq!(s.value(&["Request", "headers", "X-Sig"]), "abc-mine");
    assert_eq!(s.go("stepIn"), "Response 200 12");
    let sent = server.last();
    assert!(sent.starts_with("PUT /echo2 "), "{sent}");
    assert!(sent.contains("X-Sig: abc-mine"), "{sent}");
    assert!(sent.contains("X-Key: k3y-secret"), "{sent}");
    assert!(sent.ends_with("{\"id\": 2}"), "{sent}");
    let r = s.set(None, "method", "GET");
    assert!(
        r["message"].as_str().unwrap().contains("already sent"),
        "{r}"
    );

    // A variable set here is what later requests use.
    let r = s.request(
        "setVariable",
        json!({"variablesReference": 1, "name": "token", "value": "changed"}),
    );
    assert_eq!(r["body"]["value"], "changed", "{r}");
    s.breakpoints(json!([18]));
    assert_eq!(s.go("continue"), "Response 200 18");
    assert!(
        server.last().contains("X-Token: changed"),
        "{}",
        server.last()
    );
    s.repl("GET {{host}}/echo\nX-Key: {{api_key}}");
    assert!(server.last().contains("k3y-secret"));
}

#[test]
fn the_cookie_jar_shows_what_set_each_cookie_and_can_be_changed() {
    let server = serve();
    let flow = "# @name login\nGET {{host}}/login\nHTTP 200\n\nGET {{host}}/echo\nHTTP 200\n\nGET {{host}}/echo\nHTTP 200\n\nGET {{host}}/echo\nHTTP 200\n";
    let mut s = Session::start(&server, flow, &[], json!([5]));
    assert_eq!(s.value(&["Cookie Jar", "sid"]), "s1");
    let origin = s.value(&["Cookie Jar", "sid", "origin"]);
    assert!(
        origin.starts_with("set by ") && origin.ends_with("#login"),
        "{origin}"
    );
    let r = s.set_in("Cookie Jar", "sid", "mine");
    assert_eq!(r["body"]["value"], "mine", "{r}");
    assert_eq!(s.set_in("Cookie Jar", "sid", "a; b")["success"], false);
    assert_eq!(s.set_in("Cookie Jar", "nope", "a")["success"], false);
    assert_eq!(s.value(&["Cookie Jar", "sid", "origin"]), "set by hand");
    s.go("next");
    assert!(
        server.last().contains("Cookie: sid=mine"),
        "{}",
        server.last()
    );

    // While a request is under way, a change is for those that follow.
    assert_eq!(s.go("stepIn"), "Ready to send 8");
    s.repl("js cookies.delete(\"sid\")");
    s.go("stepOut");
    s.go("next");
    assert!(!server.last().contains("Cookie:"), "{}", server.last());
    assert_eq!(s.value(&["Cookie Jar", "(no cookies)"]), "");
}

#[test]
fn repeated_names_can_each_be_changed() {
    let server = serve();
    let flow = "GET {{host}}/echo\n[Query]\na: 1\na: 2\nHTTP 200\n";
    let mut s = Session::start(&server, flow, &[], Value::Null);
    s.go("stepIn");
    assert_eq!(s.set(Some("query"), "a (2)", "x&y")["success"], true);
    s.go("stepIn");
    assert!(server.last().starts_with("GET /echo?a=1&a=x%26y "));
}

#[test]
fn breakpoints_stop_at_asserts_and_follow_conditions() {
    let server = serve();
    let flow = "GET {{host}}/redir
[Options]
location: true
HTTP 200
[Captures]
first: jsonpath \"$.items[0].id\"
[Asserts]
jsonpath \"$.items\" count == 2

GET {{host}}/flaky
[Options]
retry: 5
retry-interval: 20
HTTP 200

GET {{host}}/items
HTTP 200

GET {{host}}/items
HTTP 200
";
    let conditions = json!([
        8,
        {"line": 10, "condition": "first == 2"},
        {"line": 14, "condition": "status == 500"},
        {"line": 16, "condition": "first == 1"},
        {"line": 17, "condition": "$.items count == 2"},
        {"line": 19, "condition": "nope == 1"},
    ]);
    let mut s = Session::start(&server, flow, &[], conditions);
    assert_eq!(s.top(), "Assert jsonpath \"$.items\" count == 2 8");
    let wire = s.scope("Wire");
    assert_eq!(wire.len(), 2, "the redirect shows: {wire:?}");
    assert_eq!(s.value(&["Captured Variables", "first"]), "1");

    // Each attempt of a retried request stops again.
    assert_eq!(s.go("continue"), "Response 500 (fails) 14");
    assert_eq!(s.go("continue"), "Response 500 (fails) 14");
    assert_eq!(s.go("continue"), "Entry 3: GET {{host}}/items 16");
    assert_eq!(server.count("GET /flaky"), 3, "it was retried");
    assert_eq!(s.go("continue"), "Response 200 17");
    s.events.clear();
    s.ok("continue", json!({}));
    // One that can't be evaluated stops and says so.
    let mut text = String::new();
    while !text.contains("can't be evaluated") {
        let m = s.read();
        text += m["body"]["output"].as_str().unwrap_or("");
    }
    assert!(text.contains("no variable 'nope'"), "{text}");
    s.wait("stopped");
    assert_eq!(s.top(), "Entry 4: GET {{host}}/items 19");
}

#[test]
fn a_failed_assert_shows_how_it_was_evaluated() {
    let server = serve();
    let flow = "GET {{host}}/items\nHTTP 200\n[Asserts]\njsonpath \"$.items\" count == 3\n";
    let mut s = Session::start(&server, flow, &[], json!([4]));
    assert!(s.top().ends_with("(fails) 4"));
    assert_eq!(s.go("continue"), "Entry 1: GET {{host}}/items 1");
    assert_eq!(s.value(&["Evaluation", "count"]), "2");
    let verdict = s.value(&["Evaluation", "== 3"]);
    assert!(verdict.starts_with("failed: actual"), "{verdict}");
}

#[test]
fn the_console_sends_requests_with_the_state_of_the_run() {
    let server = serve();
    let flow = "GET {{host}}/login\nHTTP 200\n[Captures]\ntoken: jsonpath \"$.token\"\n\nGET {{host}}/echo\nX-Mine: {{mine}}\nHTTP 200\n[Asserts]\njsonpath \"$.request\" contains \"abc\"\n";
    let mut s = Session::start(&server, flow, &[], json!([6]));
    s.repl("mine = {{token}}");
    assert_eq!(s.go("stepIn"), "Ready to send 6");

    let answer = s.repl("GET {{host}}/echo\nX-T: {{token}}\nHTTP 200\n[Captures]\nmore: status");
    assert!(answer.starts_with("200 in "), "{answer}");
    let sent = server.last();
    assert!(
        sent.contains("X-T: abc") && sent.contains("Cookie: sid=s1"),
        "{sent}"
    );
    assert_eq!(s.repl("more"), "200");
    assert_eq!(s.repl("$.request contains \"abc\""), "passed");
    assert!(s
        .repl("jsonpath \"$.request\" contains \"zzz\"")
        .starts_with("failed: actual"));
    assert_eq!(s.repl("header \"content-type\""), "\"application/json\"");
    assert_eq!(s.repl("js response.status + vars.get('more')"), "400");
    s.repl("js vars.set('fromJs', 5)");
    assert_eq!(s.repl("{{fromJs}}!"), "5!");
    s.repl("js const twice = 2 * vars.get('fromJs'); vars.set('twice', twice)");
    assert_eq!(s.repl("twice"), "10");
    let thrown = s.evaluate("js throw new Error('no luck')", "repl");
    assert!(thrown.unwrap_err().contains("no luck"));
    // Parsing for a second time must not run anything twice.
    s.repl("js vars.set('n', 1)");
    let failed = s.evaluate(
        "js (vars.set('n', vars.get('n') + 1), JSON.parse('{'))",
        "repl",
    );
    assert!(failed.is_err());

    assert_eq!(s.repl("twice == 10"), "true");
    assert_eq!(s.repl("twice != 10"), "false");
    assert!(s.evaluate("nope == 10", "repl").is_err());
    assert_eq!(s.repl("{{newUuid}}").len(), 36);
    for name in ["newDate", "newUuid", "getEnv"] {
        let refused = s.evaluate(&format!("{name} = 1"), "repl").unwrap_err();
        assert!(refused.contains("Hurl function"), "{refused}");
    }
    assert!(s.repl("help").contains("save"));
    assert!(s.evaluate("mine = {{api_key}}", "repl").is_err());
    assert!(s
        .evaluate("GET http://127.0.0.1:1/", "repl")
        .unwrap_err()
        .contains("connect"));

    // The paused request is untouched by all that.
    assert_eq!(s.go("stepIn"), "Response 200 8");
    assert!(server.last().contains("X-Mine: abc"), "{}", server.last());
    s.repl("GET {{host}}/items");
    assert_eq!(s.repl("$.items count"), "2");
    assert!(s.go("next").starts_with("Assert jsonpath"));
    assert!(s.evaluate("$.request", "watch").unwrap().contains("X-Mine"));
}

#[test]
fn watch_and_hover_never_send_or_change() {
    let server = serve();
    let mut s = Session::start(&server, FLOW, &[SIGN], json!([8]));
    let before = server.seen.lock().unwrap().len();
    for context in ["watch", "hover", "clipboard", "variables"] {
        let _ = s.evaluate("GET {{host}}/echo", context);
        assert!(s.evaluate("token = x", context).is_err());
        assert!(s.evaluate("js vars.set('token', 1)", context).is_err());
        assert!(s.evaluate("save", context).is_err());
    }
    assert_eq!(server.seen.lock().unwrap().len(), before);
    assert_eq!(s.repl("token"), "abc");
    assert_eq!(s.text(), FLOW);
}

#[test]
fn save_adds_what_worked_to_the_file() {
    let server = serve();
    let flow = "GET {{host}}/login\nHTTP 200\n[Asserts]\nstatus == 200\n\n# next\nGET {{host}}/echo\nX-Id: {{uid}}\nHTTP 200\n";
    let mut s = Session::start(&server, flow, &[], json!([4, 8]));
    assert!(s
        .evaluate("save", "repl")
        .unwrap_err()
        .contains("Nothing to save"));
    s.repl("$.user.id == 8");
    assert!(
        s.evaluate("save", "repl").is_err(),
        "a failed assert isn't saved"
    );
    s.repl("$.user.id == 7");
    assert!(s.repl("save").contains("flow.hurl:5"));
    s.repl("$.user.id");
    assert!(s
        .evaluate("save", "repl")
        .unwrap_err()
        .contains("save token"));
    assert!(s.evaluate("save a b", "repl").is_err());
    s.repl("save uid");
    s.repl("GET {{host}}/items");
    s.repl("$.items count == 2");
    s.repl("save");
    s.repl("GET {{host}}/redir");
    s.repl("save hop");
    let expected = "GET {{host}}/login\nHTTP 200\n[Asserts]\nstatus == 200\njsonpath \"$.user.id\" == 7\n[Captures]\nuid: jsonpath \"$.user.id\"\n\nGET {{host}}/items\nHTTP 200\n[Asserts]\njsonpath \"$.items\" count == 2\n\n# @name hop\nGET {{host}}/redir\nHTTP 302\n\n# next\nGET {{host}}/echo\nX-Id: {{uid}}\nHTTP 200\n";
    assert_eq!(s.text(), expected);

    // The run goes on where it was: past what the console sent already, to the breakpoint
    // that moved with its line.
    assert_eq!(s.go("continue"), "Entry 4: GET {{host}}/echo 19");
    assert_eq!(server.count("GET /items"), 1);
    assert_eq!(s.go("next"), "End of file 21");
    assert!(server.last().contains("X-Id: 7"), "{}", server.last());

    // A file that changed meanwhile is left alone.
    s.repl("status == 200");
    let edited = format!("{expected}# mine\n");
    std::fs::write(&s.file, &edited).unwrap();
    assert!(s.evaluate("save", "repl").unwrap_err().contains("changed"));
    assert_eq!(s.text(), edited);
}

#[test]
fn lines_stay_right_after_a_save_in_the_middle_of_a_request() {
    let server = serve();
    let flow = "GET {{host}}/login\r\nHTTP 200\r\n[Captures]\r\na: status\r\n[Asserts]\r\nstatus == 200\r\nstatus < 300\r\n";
    let mut s = Session::start(&server, flow, &[], json!([4]));
    s.repl("$.token");
    s.repl("save t");
    assert!(s
        .text()
        .contains("a: status\r\nt: jsonpath \"$.token\"\r\n[Asserts]\r\n"));
    assert_eq!(s.go("next"), "Assert status == 200 7");
    assert_eq!(s.go("next"), "Assert status < 300 8");
}

#[test]
fn ending_the_session_sends_nothing_more() {
    let server = serve();
    let mut s = Session::start(&server, FLOW, &[SIGN], Value::Null);
    assert_eq!(s.go("stepIn"), "Ready to send 1");
    s.ok("disconnect", json!({}));
    assert!(s.child.wait().unwrap().success());
    assert_eq!(server.seen.lock().unwrap().len(), 0);

    // Also while the console waits for a server.
    let mut s = Session::start(&server, FLOW, &[SIGN], Value::Null);
    s.send(
        "evaluate",
        json!({"expression": "GET {{host}}/slow", "context": "repl"}),
    );
    while server.count("GET /slow") == 0 {
        std::thread::sleep(Duration::from_millis(20));
    }
    let start = std::time::Instant::now();
    s.ok("terminate", json!({}));
    s.child.wait().unwrap();
    assert!(start.elapsed() < Duration::from_secs(5));
}

#[test]
fn the_console_completes_variables_queries_and_filters() {
    let server = serve();
    let mut s = Session::start(&server, FLOW, &[SIGN], json!([8]));
    let mut complete = |text: &str| -> Vec<String> {
        let column = text.encode_utf16().count() + 1;
        let body = s.ok("completions", json!({"text": text, "column": column}));
        let targets = body["targets"].as_array().unwrap().clone();
        targets
            .iter()
            .map(|t| t["text"].as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(complete("GET {{ho"), ["host}}"]);
    assert_eq!(complete("é {{tok"), ["token}}"]);
    assert_eq!(complete("jsonp"), ["jsonpath \"$."]);
    assert_eq!(complete("jsonpath \"$.items\" cou"), ["count"]);
    assert_eq!(complete("$.items cou"), ["count"]);
    assert_eq!(complete("OPT"), ["OPTIONS "]);
}

#[test]
fn an_invalidated_event_follows_a_request_in_the_console() {
    let server = serve();
    let mut s = Session::start(&server, FLOW, &[SIGN], Value::Null);
    s.repl("GET {{host}}/items");
    s.wait("invalidated");
    assert!(!s.output().contains("k3y"));
    assert!(Path::new(&s.file).exists());
}

#[test]
fn redacted_captures_are_sent_for_real_and_show_as_dots() {
    let server = serve();
    let flow = "GET {{host}}/login\nHTTP 200\n[Captures]\ntoken: jsonpath \"$.token\" redact\nsid: cookie \"sid\" redact\n\n# @before call.js\nGET {{host}}/one\nX-T: {{token}}\nX-I: {{inner}}\nHTTP 200\n\nGET {{host}}/two\nX-T: {{token}}\nX-Mine: {{mine}}\nHTTP 200\n";
    let call = "vars.set('inner', hurl.run('_login.hurl').captures.t);\n";
    let mut s = Session::start(&server, flow, &[("call.js", call)], json!([8]));
    std::fs::write(
        s.file.with_file_name("_login.hurl"),
        "GET {{host}}/login\nHTTP 200\n[Captures]\nt: jsonpath \"$.token\" redact\n",
    )
    .unwrap();
    const DOTS: &str = "••••••";
    assert_eq!(s.value(&["Captured Variables", "token"]), DOTS);
    assert_eq!(s.value(&["Captured Variables", "sid"]), DOTS);
    assert!(s
        .value(&["Used by This Request", "token"])
        .starts_with(DOTS));
    for context in ["watch", "hover", "repl"] {
        assert_eq!(s.evaluate("token", context).unwrap(), DOTS);
        assert_eq!(
            s.evaluate("{{token}}!", context).unwrap(),
            format!("{DOTS}!")
        );
    }
    assert!(!s.repl("js vars.get('token')").contains("abc"));
    assert!(s.evaluate("mine = {{token}}", "repl").is_err());

    // The console sends the real one, and can capture its own.
    s.repl("GET {{host}}/three\nX-T: {{token}}");
    assert!(server.last().contains("X-T: abc"), "{}", server.last());
    s.repl("GET {{host}}/items\nHTTP 200\n[Captures]\nmine: jsonpath \"$.items[1].name\" redact");
    assert_eq!(s.repl("mine"), DOTS);
    assert!(!s.output().contains("mine = \"b\""), "{}", s.output());

    s.breakpoints(json!([13]));
    s.go("continue");
    let sent = server.last();
    assert!(
        sent.starts_with("GET /one ")
            && sent.contains("X-T: abc")
            && sent.contains("X-I: abc")
            && sent.contains("sid=s1"),
        "{sent}"
    );
    assert_eq!(s.value(&["Captured Variables", "inner"]), DOTS);
    assert_eq!(s.go("stepIn"), "Ready to send 13");
    assert_eq!(s.value(&["Request", "headers", "X-T"]), DOTS);
    // A new one, captured while the request waits, is for the requests after it.
    s.repl("GET {{host}}/login\nHTTP 200\n[Captures]\nlate: jsonpath \"$.token\" redact");
    assert_eq!(s.repl("late"), DOTS);
    s.go("next");
    let sent = server.last();
    assert!(
        sent.contains("X-T: abc") && sent.contains("X-Mine: b"),
        "{sent}"
    );
    assert!(!s.output().contains("abc"), "{}", s.output());
}
