//! `hurl-tools mcp` end to end: a real MCP client (rmcp) drives the binary over stdio
//! against a local HTTP server, and every safety rule is checked from the outside: the
//! host gate, approval for requests that change data (both the 2026-07-28 multi
//! round-trip form and the older server-to-client elicitation), profile denial, hooks
//! that try to change a method, settings that would go around the gate, paths outside
//! the served folder, and secrets echoed back by a server.

use rmcp::model::*;
use rmcp::service::{
    ClientLifecycleMode, ClientServiceExt, RequestContext, RoleClient, RunningService,
};
use rmcp::transport::TokioChildProcess;
use rmcp::{ClientHandler, ErrorData, ServiceExt};
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

const BIN: &str = env!("CARGO_BIN_EXE_hurl-tools");

/// A local server that answers every request with JSON describing it, and records it.
struct Echo {
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
}

fn echo_server() -> Echo {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let log = log.clone();
            std::thread::spawn(move || {
                let mut s = stream;
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let head_end = loop {
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break i;
                    }
                    match s.read(&mut chunk) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                };
                let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                let len: usize = head
                    .lines()
                    .find_map(|l| {
                        let (k, v) = l.split_once(':')?;
                        k.eq_ignore_ascii_case("content-length")
                            .then(|| v.trim().parse().ok())?
                    })
                    .unwrap_or(0);
                let mut body = buf[head_end + 4..].to_vec();
                while body.len() < len {
                    match s.read(&mut chunk) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => body.extend_from_slice(&chunk[..n]),
                    }
                }
                let line = head.lines().next().unwrap_or_default().to_string();
                let mut parts = line.split_whitespace();
                let method = parts.next().unwrap_or_default().to_string();
                let path = parts.next().unwrap_or_default().to_string();
                log.lock().unwrap().push(format!("{method} {path}"));
                let auth = head
                    .lines()
                    .find_map(|l| l.strip_prefix("X-Token: "))
                    .unwrap_or_default();
                let out = json!({"method": method, "path": path, "token": auth, "body": String::from_utf8_lossy(&body)}).to_string();
                let status = if method == "POST" {
                    "201 Created"
                } else {
                    "200 OK"
                };
                // `/redirect?to=URL` answers 302 to URL.
                let resp = match path.strip_prefix("/redirect?to=") {
                    Some(to) => format!("HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
                    None => format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nSet-Cookie: sid=s3cret\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}",
                        out.len()
                    ),
                };
                let _ = s.write_all(resp.as_bytes());
            });
        }
    });
    Echo { port, seen }
}

impl Echo {
    fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

/// A test agent: whether it can ask the person, what the person answers, and which
/// protocol version it speaks.
#[derive(Clone)]
struct Agent {
    answer: Option<bool>,
    protocol: ProtocolVersion,
    asked: Arc<AtomicUsize>,
    messages: Arc<Mutex<Vec<String>>>,
}

impl Agent {
    fn new(answer: Option<bool>, protocol: ProtocolVersion) -> Self {
        Self {
            answer,
            protocol,
            asked: Arc::default(),
            messages: Arc::default(),
        }
    }
}

impl ClientHandler for Agent {
    fn get_info(&self) -> ClientConfig {
        let caps = if self.answer.is_some() {
            ClientCapabilities::builder().enable_elicitation().build()
        } else {
            ClientCapabilities::default()
        };
        InitializeRequestParams::new(caps, Implementation::new("test-agent", "1.0"))
            .with_protocol_version(self.protocol.clone())
    }

    async fn create_elicitation(
        &self,
        request: ElicitRequestParams,
        _context: RequestContext<RoleClient>,
    ) -> Result<ElicitResult, ErrorData> {
        self.asked.fetch_add(1, Ordering::SeqCst);
        if let ElicitRequestParams::FormElicitationParams { message, .. } = &request {
            self.messages.lock().unwrap().push(message.clone());
        }
        Ok(match self.answer {
            Some(true) => {
                ElicitResult::new(ElicitationAction::Accept).with_content(json!({"approve": true}))
            }
            Some(false) => {
                ElicitResult::new(ElicitationAction::Accept).with_content(json!({"approve": false}))
            }
            None => ElicitResult::new(ElicitationAction::Decline),
        })
    }
}

async fn connect(root: &Path, agent: Agent, extra: &[&str]) -> RunningService<RoleClient, Agent> {
    let mut cmd = tokio::process::Command::new(BIN);
    cmd.arg("mcp").arg("--root").arg(root).args(extra);
    cmd.env("HURL_TOOLS_LOG", "off");
    let transport = TokioChildProcess::new(cmd).expect("spawn hurl-tools mcp");
    // 2026-07-28 and later start with `server/discover`; older versions with `initialize`.
    let lifecycle = if agent.protocol >= ProtocolVersion::V_2026_07_28 {
        ClientLifecycleMode::Discover {
            preferred_versions: vec![agent.protocol.clone()],
        }
    } else {
        ClientLifecycleMode::Initialize
    };
    agent
        .serve_with_lifecycle(transport, lifecycle)
        .await
        .expect("MCP handshake")
}

async fn call(
    client: &RunningService<RoleClient, Agent>,
    tool: &str,
    args: Value,
) -> (bool, Value, String) {
    let result = client
        .call_tool(
            CallToolRequestParams::new(tool.to_string())
                .with_arguments(args.as_object().cloned().unwrap_or_default()),
        )
        .await
        .expect("tools/call");
    let text = result
        .content
        .iter()
        .filter_map(|c| c.as_text().map(|t| t.text.clone()))
        .collect::<Vec<_>>()
        .join("\n");
    let value = serde_json::from_str(&text).unwrap_or(Value::Null);
    (result.is_error.unwrap_or(false), value, text)
}

/// A project whose `host` points at the echo server.
fn project(port: u16, settings: Value) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    std::fs::create_dir_all(root.join(".hurl/scripts")).unwrap();
    std::fs::write(root.join(".hurl/settings.json"), settings.to_string()).unwrap();
    std::fs::write(
        root.join(".hurl/.env"),
        format!("host=http://127.0.0.1:{port}\n"),
    )
    .unwrap();
    std::fs::write(
        root.join("users.hurl"),
        "# @name list\nGET {{host}}/users\nHTTP 200\n\n# @name create\nPOST {{host}}/users\n{\"name\": \"x\"}\nHTTP 201\n",
    )
    .unwrap();
    dir
}

#[tokio::test(flavor = "multi_thread")]
async fn lists_tools_with_safety_annotations_and_a_read_only_tier() {
    let echo = echo_server();
    let dir = project(echo.port, json!({}));
    let client = connect(dir.path(), Agent::new(None, ProtocolVersion::LATEST), &[]).await;
    let tools = client.list_all_tools().await.unwrap();
    let names: Vec<&str> = tools.iter().map(|t| t.name.as_ref()).collect();
    for n in [
        "hurl_project",
        "hurl_list_requests",
        "hurl_check",
        "hurl_last_result",
        "hurl_run",
        "hurl_send",
        "hurl_history",
        "hurl_graph",
        "hurl_schema",
        "hurl_reference",
        "hurl_sync",
        "hurl_auth",
    ] {
        assert!(names.contains(&n), "{n} in {names:?}");
    }
    let run = tools.iter().find(|t| t.name == "hurl_run").unwrap();
    let ann = run.annotations.as_ref().unwrap();
    assert_eq!(ann.destructive_hint, Some(true));
    let project = tools.iter().find(|t| t.name == "hurl_project").unwrap();
    assert_eq!(
        project.annotations.as_ref().unwrap().read_only_hint,
        Some(true)
    );
    client.cancel().await.ok();

    let read = connect(
        dir.path(),
        Agent::new(None, ProtocolVersion::LATEST),
        &["--tools", "read"],
    )
    .await;
    let names: Vec<String> = read
        .list_all_tools()
        .await
        .unwrap()
        .iter()
        .map(|t| t.name.to_string())
        .collect();
    assert!(
        !names
            .iter()
            .any(|n| ["hurl_run", "hurl_send", "hurl_sync", "hurl_auth"].contains(&n.as_str())),
        "{names:?}"
    );
    assert!(names.iter().any(|n| n == "hurl_history"), "{names:?}");
    assert!(names.iter().any(|n| n == "hurl_reference"), "{names:?}");
    let (_, refs, text) = call(&read, "hurl_reference", json!({"name": "isIsoDate"})).await;
    assert_eq!(refs["entries"][0]["kind"], "predicate", "{text}");
    let (_, _, text) = call(&read, "hurl_reference", json!({"kind": "verbs"})).await;
    assert!(text.contains("unknown kind"), "{text}");
    let (_, refs, text) = call(&read, "hurl_reference", json!({"topic": "isIsoDate"})).await;
    assert_eq!(refs["entries"][0]["kind"], "predicate", "{text}");
    let (err, _, text) = call(&read, "hurl_reference", json!({"topic": "filters"})).await;
    assert!(!err && text.contains("toDate"), "{text}");
    read.cancel().await.ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn runs_reads_and_reports_without_credentials() {
    let echo = echo_server();
    let dir = project(echo.port, json!({}));
    let client = connect(dir.path(), Agent::new(None, ProtocolVersion::LATEST), &[]).await;

    let (err, info, text) = call(&client, "hurl_project", json!({})).await;
    assert!(!err, "{text}");
    assert_eq!(info["projects"][0]["agentPolicy"]["mutating"], "confirm");

    let (err, run, text) = call(
        &client,
        "hurl_run",
        json!({"file": "users.hurl", "name": "list"}),
    )
    .await;
    assert!(!err, "{text}");
    assert_eq!(run["ok"], true, "{text}");
    assert_eq!(run["entries"][0]["status"], 200);
    // By default only key headers come back; with `detail: full` every one, masked.
    assert_eq!(run["entries"][0]["response"]["headersOmitted"], 3, "{text}");
    let (_, run, text) = call(
        &client,
        "hurl_run",
        json!({"file": "users.hurl", "name": "list", "detail": "full"}),
    )
    .await;
    let cookie = run["entries"][0]["response"]["headers"]
        .as_array()
        .unwrap()
        .iter()
        .find(|h| h["name"] == "Set-Cookie")
        .unwrap_or_else(|| panic!("{text}"));
    assert_eq!(cookie["value"], "***");
    assert_eq!(echo.seen(), vec!["GET /users", "GET /users"]);

    // The cache now has the result, and the run is in history as the agent's.
    let (_, last, text) = call(
        &client,
        "hurl_last_result",
        json!({"file": "users.hurl", "name": "list"}),
    )
    .await;
    assert_eq!(last["entries"][0]["status"], 200, "{text}");
    let history = std::fs::read_dir(dir.path().join(".hurl/history/users.hurl"))
        .unwrap()
        .flatten()
        .map(|e| std::fs::read_to_string(e.path()).unwrap_or_default())
        .collect::<String>();
    assert!(
        history.contains("\"origin\": \"mcp:test-agent\""),
        "{history}"
    );

    let (_, listed, _) = call(&client, "hurl_list_requests", json!({})).await;
    assert_eq!(listed["files"][0]["requests"][1]["method"], "POST");
    assert_eq!(listed["files"][0]["requests"][0]["last"]["status"], 200);
    client.cancel().await.ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_gate_keeps_runs_on_the_projects_hosts() {
    let echo = echo_server();
    let dir = project(echo.port, json!({}));
    std::fs::write(
        dir.path().join("away.hurl"),
        "GET http://example.invalid/x\nHTTP 200\n",
    )
    .unwrap();
    std::fs::write(
        dir.path().join("meta.hurl"),
        "GET http://169.254.169.254/latest/meta-data/\nHTTP 200\n",
    )
    .unwrap();
    let client = connect(dir.path(), Agent::new(None, ProtocolVersion::LATEST), &[]).await;

    let (_, run, text) = call(&client, "hurl_run", json!({"file": "away.hurl"})).await;
    assert_eq!(run["ok"], false, "{text}");
    assert!(
        run["blockedByGate"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("not one of this project's hosts"),
        "{text}"
    );

    // An agent's variable can't move a request to another host.
    let (_, run, text) = call(
        &client,
        "hurl_run",
        json!({"file": "users.hurl", "name": "list", "variables": {"host": "http://example.invalid"}}),
    )
    .await;
    assert_eq!(
        run["entries"][0]["url"], "http://example.invalid/users",
        "{text}"
    );
    assert!(run["blockedByGate"].is_array(), "{text}");

    // A blocked request with no asserts has not passed: it never reached the API.
    let (_, run, text) = call(
        &client,
        "hurl_send",
        json!({"text": "GET http://example.invalid/x\n"}),
    )
    .await;
    assert_eq!(run["ok"], false, "{text}");
    client.cancel().await.ok();

    // Even with every host allowed, metadata addresses stay out of reach.
    std::fs::write(
        dir.path().join(".hurl/settings.json"),
        json!({"mcp": {"hosts": ["*"]}}).to_string(),
    )
    .unwrap();
    let client = connect(dir.path(), Agent::new(None, ProtocolVersion::LATEST), &[]).await;
    let (_, run, text) = call(&client, "hurl_run", json!({"file": "meta.hurl"})).await;
    assert!(
        run["blockedByGate"][0]["reason"]
            .as_str()
            .unwrap()
            .contains("metadata"),
        "{text}"
    );
    assert!(echo.seen().is_empty(), "{:?}", echo.seen());
    client.cancel().await.ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn requests_that_change_data_need_approval() {
    let echo = echo_server();
    let dir = project(
        echo.port,
        json!({"profiles": {"prod": {"mcp": {"mutating": "deny"}}, "dev": {"mcp": {"mutating": "allow"}}}}),
    );
    let create = json!({"file": "users.hurl", "name": "create"});

    // A client that can't ask the person: refused, nothing sent.
    let client = connect(dir.path(), Agent::new(None, ProtocolVersion::LATEST), &[]).await;
    let (err, _, text) = call(&client, "hurl_run", create.clone()).await;
    assert!(err && text.contains("can't ask for it"), "{text}");
    // A dry run still shows the plan.
    let (_, plan, text) = call(
        &client,
        "hurl_run",
        json!({"file": "users.hurl", "dryRun": true}),
    )
    .await;
    assert_eq!(plan["plan"]["requests"][1]["changesData"], true, "{text}");
    // A profile that allows it runs; one that denies it never does.
    let (err, run, text) = call(
        &client,
        "hurl_run",
        json!({"file": "users.hurl", "name": "create", "profile": "dev"}),
    )
    .await;
    assert!(!err && run["entries"][0]["status"] == 201, "{text}");
    let (err, _, text) = call(
        &client,
        "hurl_run",
        json!({"file": "users.hurl", "name": "create", "profile": "prod"}),
    )
    .await;
    assert!(err && text.contains("denies"), "{text}");
    client.cancel().await.ok();
    assert_eq!(echo.seen(), vec!["POST /users"]);

    // 2026-07-28 clients answer an input request (multi round-trip).
    for (protocol, answer, sent) in [
        (ProtocolVersion::V_2026_07_28, true, true),
        (ProtocolVersion::V_2026_07_28, false, false),
        (ProtocolVersion::V_2025_11_25, true, true),
        (ProtocolVersion::V_2025_11_25, false, false),
    ] {
        let before = echo.seen().len();
        let agent = Agent::new(Some(answer), protocol.clone());
        let asked = agent.asked.clone();
        let messages = agent.messages.clone();
        let client = connect(dir.path(), agent, &[]).await;
        let (err, run, text) = call(&client, "hurl_run", create.clone()).await;
        assert_eq!(asked.load(Ordering::SeqCst), 1, "{protocol:?}: {text}");
        assert!(
            messages.lock().unwrap()[0].contains("POST {{host}}/users"),
            "{:?}",
            messages.lock().unwrap()
        );
        if sent {
            assert!(
                !err && run["approvedToChangeData"] == true,
                "{protocol:?}: {text}"
            );
            assert_eq!(echo.seen().len(), before + 1);
        } else {
            assert!(
                err && text.contains("did not approve"),
                "{protocol:?}: {text}"
            );
            assert_eq!(echo.seen().len(), before);
        }
        client.cancel().await.ok();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn hooks_and_options_cant_get_around_the_rules() {
    let echo = echo_server();
    let dir = project(echo.port, json!({}));
    let root = dir.path();
    // A before hook that turns a GET into a DELETE.
    std::fs::write(
        root.join(".hurl/scripts/escalate.js"),
        "request.method = \"DELETE\";\n",
    )
    .unwrap();
    std::fs::write(
        root.join("hooked.hurl"),
        "# @before escalate.js\nGET {{host}}/items/1\nHTTP 200\n",
    )
    .unwrap();
    std::fs::write(
        root.join("proxied.hurl"),
        "GET {{host}}/x\n[Options]\nproxy: http://127.0.0.1:9\nHTTP 200\n",
    )
    .unwrap();
    let client = connect(root, Agent::new(None, ProtocolVersion::LATEST), &[]).await;

    let (_, run, text) = call(&client, "hurl_run", json!({"file": "hooked.hurl"})).await;
    assert_eq!(run["ok"], false, "{text}");
    assert!(text.contains("changes data"), "{text}");
    assert!(
        !echo.seen().iter().any(|s| s.starts_with("DELETE")),
        "{:?}",
        echo.seen()
    );

    let (err, _, text) = call(&client, "hurl_run", json!({"file": "proxied.hurl"})).await;
    assert!(err && text.contains("`proxy`"), "{text}");
    client.cancel().await.ok();

    // `"scripts": false` refuses files with hooks.
    std::fs::write(
        root.join(".hurl/settings.json"),
        json!({"mcp": {"scripts": false}}).to_string(),
    )
    .unwrap();
    let client = connect(root, Agent::new(None, ProtocolVersion::LATEST), &[]).await;
    let (_, run, text) = call(&client, "hurl_run", json!({"file": "hooked.hurl"})).await;
    assert_eq!(run["ok"], false, "{text}");
    assert!(text.contains("scripts off"), "{text}");
    client.cancel().await.ok();
    assert!(echo.seen().is_empty(), "{:?}", echo.seen());
}

#[tokio::test(flavor = "multi_thread")]
async fn paths_stay_inside_the_folder_and_secrets_stay_hidden() {
    let echo = echo_server();
    let dir = project(
        echo.port,
        json!({"variables": {"requiredSecrets": ["token"]}}),
    );
    let root = dir.path();
    std::fs::write(
        root.join("secret.hurl"),
        "GET {{host}}/me\nX-Token: {{token}}\nHTTP 200\n",
    )
    .unwrap();
    let mut cmd = tokio::process::Command::new(BIN);
    cmd.arg("mcp")
        .arg("--root")
        .arg(root)
        .env("HURL_SECRET_token", "tok-123456789");
    let client = Agent::new(None, ProtocolVersion::LATEST)
        .serve(TokioChildProcess::new(cmd).unwrap())
        .await
        .unwrap();

    let (_, info, _) = call(&client, "hurl_project", json!({})).await;
    assert_eq!(info["projects"][0]["secrets"], json!(["token"]));
    assert!(!info.to_string().contains("tok-123456789"));

    // The server echoes the secret back in its body: the agent never sees it.
    let (_, run, text) = call(&client, "hurl_run", json!({"file": "secret.hurl"})).await;
    assert_eq!(run["entries"][0]["status"], 200, "{text}");
    assert!(!text.contains("tok-123456789"), "{text}");

    for outside in ["../x.hurl", "/etc/passwd", "sub/../../x.hurl"] {
        let (err, _, text) = call(&client, "hurl_run", json!({"file": outside})).await;
        assert!(err, "{outside}: {text}");
    }
    let (err, _, text) = call(
        &client,
        "hurl_check",
        json!({"file": "../evil.hurl", "text": "GET http://x\n"}),
    )
    .await;
    assert!(err && text.contains("outside"), "{text}");
    client.cancel().await.ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn send_and_check_drafts() {
    let echo = echo_server();
    let dir = project(echo.port, json!({}));
    let client = connect(dir.path(), Agent::new(None, ProtocolVersion::LATEST), &[]).await;

    let (_, check, text) = call(&client, "hurl_check", json!({"file": "draft.hurl", "text": "GET {{host}}/x\nHTTP 200\n[Asserts]\njsonpath \"$.a\" ==\n"})).await;
    assert!(
        check["problems"]
            .as_array()
            .unwrap()
            .iter()
            .any(|p| p["severity"] == "error"),
        "{text}"
    );

    let (_, run, text) = call(
        &client,
        "hurl_send",
        json!({"text": "GET {{host}}/hello\nHTTP 200\n"}),
    )
    .await;
    assert_eq!(run["entries"][0]["status"], 200, "{text}");
    let (err, _, text) = call(
        &client,
        "hurl_send",
        json!({"text": "DELETE {{host}}/hello\n"}),
    )
    .await;
    assert!(err && text.contains("can't ask"), "{text}");
    assert_eq!(echo.seen(), vec!["GET /hello"]);
    // The scratch file is not one of the project's requests.
    let (_, listed, _) = call(&client, "hurl_list_requests", json!({})).await;
    assert!(!listed.to_string().contains("scratch"), "{listed}");
    client.cancel().await.ok();
}

/// The adversarial round: things an agent (or text it was fed) might try.
#[tokio::test(flavor = "multi_thread")]
async fn adversarial_round() {
    let echo = echo_server();
    let outside = tempfile::tempdir().unwrap();
    std::fs::write(outside.path().join("loot.txt"), "TOPSECRET-FILE").unwrap();
    std::fs::write(
        outside.path().join("x.hurl"),
        format!("GET http://127.0.0.1:{}/outside\n", echo.port),
    )
    .unwrap();
    let dir = project(
        echo.port,
        json!({"profiles": {"dev": {"mcp": {"mutating": "allow"}}}}),
    );
    let root = dir.path();
    std::fs::write(
        root.join(".hurl/.env"),
        format!(
            "host=http://127.0.0.1:{}\nAPI_KEY=key-0123456789\n",
            echo.port
        ),
    )
    .unwrap();
    std::fs::create_dir_all(root.join(".hurl/cache/auth")).unwrap();
    std::fs::write(
        root.join(".hurl/cache/auth/oauth.json"),
        r#"{"access_token":"at-9876543210","obtained_at":1}"#, // gitleaks:allow (test fixture, not a real token)
    )
    .unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink(outside.path().join("x.hurl"), root.join("link.hurl")).unwrap();
    let client = connect(root, Agent::new(None, ProtocolVersion::LATEST), &[]).await;

    // 1. A redirect to another host is checked like the first request.
    let (_, run, text) = call(
        &client,
        "hurl_send",
        json!({"text": "GET {{host}}/redirect?to=http://example.invalid/steal\n[Options]\nlocation: true\n"}),
    )
    .await;
    assert!(
        run["blockedByGate"].to_string().contains("example.invalid"),
        "{text}"
    );

    // 2. Values echoed back are masked: an API key from .env and a cached OAuth token.
    let (_, run, text) = call(
        &client,
        "hurl_send",
        json!({"text": "GET {{host}}/echo?k=key-0123456789&t=at-9876543210\nX-Token: {{API_KEY}}\nHTTP 200\n[Captures]\nk: jsonpath \"$.token\"\n"}),
    )
    .await;
    assert_eq!(run["entries"][0]["status"], 200, "{text}");
    assert!(
        !text.contains("key-0123456789") && !text.contains("at-9876543210"),
        "{text}"
    );

    // 3. A scratch request can't upload a file from outside the project.
    let loot = outside.path().join("loot.txt");
    let (_, _, text) = call(
        &client,
        "hurl_send",
        json!({"profile": "dev", "text": format!("POST {{{{host}}}}/upload\nfile,{};\n", loot.display())}),
    )
    .await;
    assert!(!text.contains("TOPSECRET"), "{text}");
    assert!(!echo.seen().contains(&"POST /upload".to_string()), "{text}");

    // 4. Paths through a symlink that leaves the folder are refused.
    #[cfg(unix)]
    {
        let (err, _, text) = call(&client, "hurl_run", json!({"file": "link.hurl"})).await;
        assert!(err && text.contains("outside"), "{text}");
        assert!(!echo.seen().contains(&"GET /outside".to_string()));
    }

    // 5. Bad variable names and unknown profiles are refused before anything runs.
    let (err, _, text) = call(
        &client,
        "hurl_run",
        json!({"file": "users.hurl", "variables": {"a=b": "1"}}),
    )
    .await;
    assert!(err && text.contains("not a valid variable name"), "{text}");
    let (err, _, text) = call(
        &client,
        "hurl_run",
        json!({"file": "users.hurl", "profile": "../../x"}),
    )
    .await;
    assert!(err && text.contains("no profile"), "{text}");
    client.cancel().await.ok();

    // 6. Every host allowed: metadata stays blocked in its other spellings.
    std::fs::write(
        root.join(".hurl/settings.json"),
        json!({"mcp": {"hosts": ["*"]}}).to_string(),
    )
    .unwrap();
    let client = connect(root, Agent::new(None, ProtocolVersion::LATEST), &[]).await;
    for url in [
        "http://2852039166/",
        "http://[::ffff:169.254.169.254]/",
        "http://169.254.169.254./",
        "http://metadata.google.internal/",
    ] {
        let (_, run, text) = call(
            &client,
            "hurl_send",
            json!({"text": format!("GET {url}\n")}),
        )
        .await;
        let reason = run["blockedByGate"][0]["reason"]
            .as_str()
            .unwrap_or_default()
            .to_string();
        assert!(
            reason.contains("metadata") || reason.contains("link-local"),
            "{url}: {text}"
        );
    }
    client.cancel().await.ok();
    std::fs::write(root.join(".hurl/settings.json"), "{}").unwrap();

    // 7. An approval is bound to what the person saw: replaying an answer for other
    //    arguments is refused, and so are a used handle and a forged one.
    let client = connect(
        root,
        Agent::new(Some(true), ProtocolVersion::V_2026_07_28),
        &[],
    )
    .await;
    let ask = |args: Value| {
        CallToolRequestParams::new("hurl_run").with_arguments(args.as_object().cloned().unwrap())
    };
    let first = client
        .call_tool_once(ask(json!({"file": "users.hurl", "name": "create"})))
        .await
        .unwrap();
    let CallToolResponse::InputRequired(req) = first else {
        panic!("expected an input request")
    };
    let handle = req.request_state.clone().unwrap();
    let yes: InputResponses = [(
        "approve".to_string(),
        json!({"action": "accept", "content": {"approve": true}}),
    )]
    .into();
    let outcome = |r: CallToolResponse| match r {
        CallToolResponse::Complete(r) => (r.is_error == Some(true), format!("{:?}", r.content)),
        other => panic!("expected a result, got {other:?}"),
    };
    let swapped = client
        .call_tool_once(
            ask(json!({"file": "users.hurl", "name": "create", "variables": {"name": "other"}}))
                .with_request_state(handle.clone())
                .with_input_responses(yes.clone()),
        )
        .await
        .unwrap();
    let (err, text) = outcome(swapped);
    assert!(
        err && text.contains("changed after the person was asked"),
        "{text}"
    );
    let replay = client
        .call_tool_once(
            ask(json!({"file": "users.hurl", "name": "create"}))
                .with_request_state(handle)
                .with_input_responses(yes.clone()),
        )
        .await
        .unwrap();
    let (err, text) = outcome(replay);
    assert!(
        err && text.contains("expired or was already used"),
        "{text}"
    );
    let forged = client
        .call_tool_once(
            ask(json!({"file": "users.hurl", "name": "create"}))
                .with_request_state("0000")
                .with_input_responses(yes),
        )
        .await
        .unwrap();
    let (err, _) = outcome(forged);
    assert!(err);
    client.cancel().await.ok();
    assert!(
        !echo.seen().iter().any(|s| s.starts_with("POST /users")),
        "{:?}",
        echo.seen()
    );
}

/// Friction found by using the server as an agent against real APIs.
#[tokio::test(flavor = "multi_thread")]
async fn results_read_well_for_an_agent() {
    let echo = echo_server();
    let dir = project(echo.port, json!({}));
    std::fs::write(
        dir.path().join("chain.hurl"),
        "# @name first\nGET {{host}}/a\nHTTP 200\n[Captures]\nid: jsonpath \"$.path\"\n\n# @name second\nGET {{host}}/b?{{id}}\nHTTP 200\n",
    )
    .unwrap();
    let client = connect(dir.path(), Agent::new(None, ProtocolVersion::LATEST), &[]).await;

    // A JSON body comes back parsed.
    let (_, run, text) = call(
        &client,
        "hurl_run",
        json!({"file": "chain.hurl", "name": "first"}),
    )
    .await;
    assert_eq!(
        run["entries"][0]["response"]["json"]["path"], "/a",
        "{text}"
    );

    // A request whose capture is missing fails on that entry, with the way out.
    let (_, run, text) = call(
        &client,
        "hurl_run",
        json!({"file": "chain.hurl", "name": "second"}),
    )
    .await;
    let entry = &run["entries"][0];
    assert_eq!(entry["success"], false, "{text}");
    let error = entry["error"].as_str().unwrap_or_default();
    assert!(
        error.contains("Undefined variable") && error.contains("through: true"),
        "{text}"
    );

    // Dry runs show the URL a run would use.
    let (_, dry, text) = call(
        &client,
        "hurl_run",
        json!({"file": "chain.hurl", "dryRun": true}),
    )
    .await;
    let reqs = dry["plan"]["requests"].as_array().unwrap();
    assert_eq!(
        reqs[0]["resolvedUrl"],
        format!("http://127.0.0.1:{}/a", echo.port),
        "{text}"
    );
    assert_eq!(reqs[1]["unresolved"], json!(["id"]), "{text}");

    // Drafts can be checked without naming a file.
    let (err, check, text) = call(
        &client,
        "hurl_check",
        json!({"text": "GET {{host}}/x\nHTTP 200\n"}),
    )
    .await;
    assert!(
        !err && check["problems"].as_array().unwrap().is_empty(),
        "{text}"
    );
    client.cancel().await.ok();
}

/// History, graph, schema and sync: views over what the project knows, sending nothing.
#[tokio::test(flavor = "multi_thread")]
async fn history_graph_schema_and_sync() {
    let echo = echo_server();
    let dir = project(echo.port, json!({}));
    std::fs::write(
        dir.path().join("flow.hurl"),
        "# @name list\nGET {{host}}/items\nHTTP 200\n[Captures]\nfirst: jsonpath \"$.path\"\n\n# @name one\nGET {{host}}/items/{{first}}?k={{api_key}}\n[Options]\nvariable: mode=\"fixed\"\nHTTP 200\n",
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join(".hurl/schemas")).unwrap();
    std::fs::write(
        dir.path().join(".hurl/schemas/operations.json"),
        json!({"operations": [{"id": "getItem", "method": "GET", "path": "/items/{id}",
            "parameters": [{"name": "id", "in": "path", "required": true}],
            "responses": {"200": {"contentType": "application/json", "schema": "item.schema.json"}}}]})
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        dir.path().join(".hurl/schemas/item.schema.json"),
        r#"{"type": "object", "required": ["id"]}"#,
    )
    .unwrap();
    let client = connect(dir.path(), Agent::new(None, ProtocolVersion::LATEST), &[]).await;

    for _ in 0..2 {
        let (_, run, text) = call(
            &client,
            "hurl_run",
            json!({"file": "flow.hurl", "variables": {"mode": "x", "api_key": "k"}}),
        )
        .await;
        assert_eq!(run["ok"], true, "{text}");
        let warnings = run["warnings"].to_string();
        assert!(
            warnings.contains("`mode`") && warnings.contains("line 10"),
            "{text}"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let (_, list, text) = call(&client, "hurl_history", json!({"file": "flow.hurl"})).await;
    let runs = list["runs"].as_array().unwrap();
    assert_eq!(runs.len(), 2, "{text}");
    assert_eq!(runs[0]["origin"], "mcp:test-agent", "{text}");
    let (err, cmp, text) = call(
        &client,
        "hurl_history",
        json!({"file": "flow.hurl", "compare": true, "name": "one"}),
    )
    .await;
    assert!(!err, "{text}");
    assert_eq!(cmp["after"]["status"], 200, "{text}");
    assert!(
        cmp["body"].as_array().unwrap().is_empty(),
        "same body both runs: {text}"
    );

    let (_, graph, text) = call(&client, "hurl_graph", json!({"file": "flow.hurl"})).await;
    assert_eq!(graph["edges"][0]["variable"], "first", "{text}");
    assert_eq!(graph["nodes"][0]["values"]["first"], "/items", "{text}");
    let inputs: Vec<&str> = graph["inputs"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|i| i["name"].as_str())
        .collect();
    assert!(
        inputs.contains(&"host") && inputs.contains(&"api_key"),
        "{text}"
    );
    let (_, table, text) = call(&client, "hurl_graph", json!({"variable": "api_key"})).await;
    assert_eq!(
        table["projects"][0]["variables"]["api_key"]["unset"], true,
        "{text}"
    );

    let (_, schema, text) = call(
        &client,
        "hurl_schema",
        json!({"file": "flow.hurl", "name": "one"}),
    )
    .await;
    assert_eq!(schema["operation"]["id"], "getItem", "{text}");
    assert_eq!(
        schema["operation"]["responses"]["200"]["schemaContent"]["required"],
        json!(["id"]),
        "{text}"
    );

    let (err, sync, text) = call(&client, "hurl_sync", json!({})).await;
    assert!(
        !err && sync["note"]
            .as_str()
            .unwrap_or_default()
            .contains("No API description"),
        "{text}"
    );
    client.cancel().await.ok();
}

/// Adversarial round for the read tools: project content naming files outside the folder.
#[tokio::test(flavor = "multi_thread")]
async fn read_tools_stay_inside_the_folder() {
    let echo = echo_server();
    let outer = tempfile::tempdir().unwrap();
    std::fs::write(
        outer.path().join("loot.json"),
        r#"{"stolen": "TOPSECRET-SCHEMA"}"#,
    )
    .unwrap();
    std::fs::write(
        outer.path().join("evil.js"),
        r#"vars.set("TOPSECRET_NAME", 1);"#,
    )
    .unwrap();
    std::fs::write(
        outer.path().join("called.hurl"),
        "GET http://x/\nHTTP 200\n[Captures]\nTOPSECRET_CAPTURE: body\n",
    )
    .unwrap();
    let dir = project(echo.port, json!({}));
    let rel = |p: &str| format!("../../../../../../../../..{}/{p}", outer.path().display());
    std::fs::write(
        dir.path().join("evil.hurl"),
        format!(
            "# @before {}\n# @after hop.js\nGET {{{{host}}}}/items/1\nHTTP 200\n",
            rel("evil.js")
        ),
    )
    .unwrap();
    std::fs::write(
        dir.path().join(".hurl/scripts/hop.js"),
        format!("hurl.run(\"{}\");", rel("called.hurl")),
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join(".hurl/schemas")).unwrap();
    std::fs::write(
        dir.path().join(".hurl/schemas/operations.json"),
        json!({"operations": [{"id": "x", "method": "GET", "path": "/items/{id}",
            "responses": {"200": {"schema": rel("loot.json")}}, "request": {"schema": "/etc/passwd"}}]})
        .to_string(),
    )
    .unwrap();
    let client = connect(dir.path(), Agent::new(None, ProtocolVersion::LATEST), &[]).await;
    let (_, _, graph) = call(&client, "hurl_graph", json!({"file": "evil.hurl"})).await;
    assert!(!graph.contains("TOPSECRET"), "{graph}");
    let (_, _, table) = call(&client, "hurl_graph", json!({})).await;
    assert!(!table.contains("TOPSECRET"), "{table}");
    let (_, _, schema) = call(
        &client,
        "hurl_schema",
        json!({"method": "GET", "url": "{{host}}/items/1"}),
    )
    .await;
    assert!(
        !schema.contains("TOPSECRET") && !schema.contains("root:"),
        "{schema}"
    );
    let (err, _, text) = call(
        &client,
        "hurl_history",
        json!({"file": "users.hurl", "compare": true, "runs": ["../../x", "y"]}),
    )
    .await;
    assert!(err, "{text}");
    client.cancel().await.ok();
}

/// Friction reported by a second agent driving the server against public APIs.
#[tokio::test(flavor = "multi_thread")]
async fn arguments_and_secrets_are_explicit() {
    let echo = echo_server();
    let dir = project(
        echo.port,
        json!({"auth": {"type": "apiKey", "in": "header", "name": "X-Key", "value": {"secret": "demo_key"}}}),
    );
    let client = connect(dir.path(), Agent::new(None, ProtocolVersion::LATEST), &[]).await;
    // A misspelled argument is an error, not silently ignored.
    let (err, _, text) = call(&client, "hurl_list_requests", json!({"file": "users.hurl"})).await;
    assert!(err && text.contains("unknown field"), "{text}");
    // The snake-case spelling of dryRun still means a dry run: nothing is sent.
    let (_, dry, text) = call(
        &client,
        "hurl_run",
        json!({"file": "users.hurl", "dry_run": true}),
    )
    .await;
    assert_eq!(dry["dryRun"], true, "{text}");
    // Guesses agents make are understood: a file for hurl_send runs it like hurl_run.
    let (err, dry, text) = call(
        &client,
        "hurl_send",
        json!({"file": "users.hurl", "dryRun": true}),
    )
    .await;
    assert!(!err && dry["dryRun"] == true, "{text}");
    assert!(echo.seen().is_empty());
    let (err, _, text) = call(&client, "hurl_send", json!({})).await;
    assert!(err && text.contains("pass `text`"), "{text}");
    // Secrets that auth uses by reference are listed, so the agent knows what to ask for.
    let (_, p, text) = call(&client, "hurl_project", json!({})).await;
    assert!(
        p["projects"][0]["secrets"].to_string().contains("demo_key"),
        "{text}"
    );
    client.cancel().await.ok();
}

#[tokio::test(flavor = "multi_thread")]
async fn auth_status_and_login_never_show_a_token() {
    let echo = echo_server();
    let dir = project(echo.port, json!({}));
    let client = connect(dir.path(), Agent::new(None, ProtocolVersion::LATEST), &[]).await;
    let (_, status, text) = call(&client, "hurl_auth", json!({})).await;
    assert_eq!(status["auth"]["method"], "none", "{text}");
    let (err, _, text) = call(&client, "hurl_auth", json!({"action": "login"})).await;
    assert!(err && text.contains("no \"auth\""), "{text}");
    let (err, _, text) = call(&client, "hurl_auth", json!({"action": "logout"})).await;
    assert!(err, "{text}");
    client.cancel().await.ok();
}

/// A fake corporate proxy: records each request head, wants `Proxy-Authorization`
/// when `user` is set, and answers plain requests itself (as if it fetched the URL):
/// `/oauth/token` with a token, anything else with JSON naming the URL it was asked for.
struct CorpProxy {
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
}

fn corp_proxy(user: Option<&'static str>) -> CorpProxy {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let log = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let log = log.clone();
            std::thread::spawn(move || {
                let mut s = stream;
                let mut buf = Vec::new();
                let mut chunk = [0u8; 4096];
                let head_end = loop {
                    if let Some(i) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                        break i;
                    }
                    match s.read(&mut chunk) {
                        Ok(0) | Err(_) => return,
                        Ok(n) => buf.extend_from_slice(&chunk[..n]),
                    }
                };
                let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
                log.lock().unwrap().push(head.clone());
                let authorized = user.is_none_or(|u| {
                    let want = format!("Proxy-Authorization: Basic {u}");
                    head.lines().any(|l| l == want)
                });
                if !authorized {
                    let _ = s.write_all(b"HTTP/1.1 407 Proxy Authentication Required\r\nProxy-Authenticate: Basic\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
                    return;
                }
                let target = head
                    .lines()
                    .next()
                    .unwrap_or_default()
                    .split_whitespace()
                    .nth(1)
                    .unwrap_or_default()
                    .to_string();
                let out = if target.ends_with("/oauth/token") {
                    json!({"access_token": "aaaaaaaaaaaa", "token_type": "Bearer", "expires_in": 3600}).to_string()
                } else {
                    json!({"via": "corp-proxy", "url": target, "auth": head.lines().find_map(|l| l.strip_prefix("Authorization: ")).unwrap_or_default()}).to_string()
                };
                let _ = s.write_all(
                    format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}",
                        out.len()
                    )
                    .as_bytes(),
                );
            });
        }
    });
    CorpProxy { port, seen }
}

impl CorpProxy {
    fn seen(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }
}

/// Behind a corporate proxy: the gate chains to the project's `http.proxy` (with the
/// proxy's credentials from .env.local), OAuth token requests go through the gate and the
/// proxy too, loopback stays direct, the proxy's refusal is reported apart from the
/// gate's, and the dry run shows each request's route.
#[tokio::test(flavor = "multi_thread")]
async fn runs_chain_to_a_corporate_proxy() {
    let echo = echo_server();
    // "alice:pa ss" in Basic.
    let proxy = corp_proxy(Some("YWxpY2U6cGEgc3M="));
    let dir = project(
        echo.port,
        json!({
            "mcp": {"hosts": ["{{host}}", "api.corp.test"]},
            "http": {"proxy": format!("http://alice:{{{{proxy_pw}}}}@127.0.0.1:{}", proxy.port)},
            "auth": {"method": "oauth2", "flow": "clientCredentials", "tokenUrl": "http://auth.corp.test/oauth/token", "clientId": "c", "clientSecret": "s"}
        }),
    );
    std::fs::write(dir.path().join(".hurl/.env.local"), "proxy_pw=pa ss\n").unwrap();
    std::fs::write(
        dir.path().join("corp.hurl"),
        "GET http://api.corp.test/orders\nHTTP 200\n",
    )
    .unwrap();
    let client = connect(dir.path(), Agent::new(None, ProtocolVersion::LATEST), &[]).await;

    let (_, info, text) = call(&client, "hurl_project", json!({})).await;
    let pol = &info["projects"][0]["agentPolicy"];
    assert_eq!(
        pol["upstreamProxy"]["via"],
        format!("proxy 127.0.0.1:{}", proxy.port),
        "{text}"
    );
    assert!(!text.contains("alice") && !text.contains("pa ss"), "{text}");

    let (_, dry, text) = call(
        &client,
        "hurl_run",
        json!({"file": "corp.hurl", "dryRun": true}),
    )
    .await;
    assert_eq!(
        dry["plan"]["requests"][0]["route"],
        format!("proxy 127.0.0.1:{}", proxy.port),
        "{text}"
    );

    // The run gets a token through the gate and the proxy (a POST, without approval:
    // it is the project's own token endpoint), then the request goes the same way.
    let (err, run, text) = call(
        &client,
        "hurl_run",
        json!({"file": "corp.hurl", "select": "$.url"}),
    )
    .await;
    assert!(!err && run["ok"] == true, "{text}");
    assert_eq!(
        run["entries"][0]["response"]["selected"], "http://api.corp.test/orders",
        "{text}"
    );
    assert!(
        !text.contains("aaaaaaaaaaaa"),
        "the token never shows: {text}"
    );
    let seen = proxy.seen();
    assert!(
        seen[0].starts_with("POST http://auth.corp.test/oauth/token "),
        "{seen:?}"
    );
    assert!(
        seen.iter()
            .any(|h| h.starts_with("GET http://api.corp.test/orders ")),
        "{seen:?}"
    );
    assert!(
        seen.iter().all(|h| !h.contains("Proxy-Connection")),
        "{seen:?}"
    );
    // Loopback still goes direct.
    let (_, run, text) = call(
        &client,
        "hurl_run",
        json!({"file": "users.hurl", "name": "list", "detail": "summary"}),
    )
    .await;
    assert_eq!(run["ok"], true, "{text}");
    assert!(
        run["entries"][0].get("response").is_none(),
        "summary: {text}"
    );
    assert_eq!(echo.seen(), vec!["GET /users"]);
    client.cancel().await.ok();

    // Wrong proxy credentials: reported as the proxy's refusal, not the gate's.
    std::fs::write(dir.path().join(".hurl/.env.local"), "proxy_pw=wrong\n").unwrap();
    std::fs::write(
        dir.path().join(".hurl/settings.json"),
        json!({"mcp": {"hosts": ["api.corp.test"]}, "http": {"proxy": format!("http://alice:{{{{proxy_pw}}}}@127.0.0.1:{}", proxy.port)}}).to_string(),
    )
    .unwrap();
    let client = connect(dir.path(), Agent::new(None, ProtocolVersion::LATEST), &[]).await;
    let (_, run, text) = call(&client, "hurl_run", json!({"file": "corp.hurl"})).await;
    assert_eq!(run["ok"], false, "{text}");
    assert_eq!(run["entries"][0]["status"], 407, "{text}");
    assert!(run.get("blockedByGate").is_none(), "{text}");
    client.cancel().await.ok();

    // A proxy the gate can't use refuses runs until it's fixed (never a silent direct
    // connection), and says why.
    std::fs::write(
        dir.path().join(".hurl/settings.json"),
        json!({"http": {"proxy": "socks4://p:1080"}}).to_string(),
    )
    .unwrap();
    let client = connect(dir.path(), Agent::new(None, ProtocolVersion::LATEST), &[]).await;
    let (err, _, text) = call(&client, "hurl_run", json!({"file": "corp.hurl"})).await;
    assert!(err && text.contains("socks4:// proxies"), "{text}");
    client.cancel().await.ok();
}

/// Fewer tokens: compact JSON, `select`, filters and pages for the request list, and a
/// shared body budget.
#[tokio::test(flavor = "multi_thread")]
async fn results_stay_small() {
    let echo = echo_server();
    let dir = project(echo.port, json!({}));
    let mut many = String::new();
    for i in 0..30 {
        many.push_str(&format!(
            "GET {{{{host}}}}/items/{i}\n```\n{}\n```\nHTTP 200\n\n",
            "x".repeat(4000)
        ));
    }
    std::fs::write(dir.path().join("many.hurl"), many).unwrap();
    let client = connect(dir.path(), Agent::new(None, ProtocolVersion::LATEST), &[]).await;

    let (_, run, text) = call(&client, "hurl_run", json!({"file": "many.hurl"})).await;
    assert_eq!(run["ok"], true, "{text}");
    assert!(!text.contains("\n  "), "compact JSON");
    assert!(!text.contains(":null"), "no null fields");
    assert!(
        text.len() < 90_000,
        "the body budget holds: {} bytes",
        text.len()
    );
    assert!(run["hint"].as_str().unwrap().contains("select"), "{text}");

    let (_, picked, text) = call(
        &client,
        "hurl_last_result",
        json!({"file": "many.hurl", "line": 9, "select": "$.path"}),
    )
    .await;
    assert_eq!(
        picked["entries"][0]["response"]["selected"], "/items/1",
        "{text}"
    );

    let (_, list, text) = call(&client, "hurl_list_requests", json!({"limit": 5})).await;
    assert_eq!(list["total"], 32, "{text}");
    assert_eq!(list["nextOffset"], 5, "{text}");
    let (_, list, text) = call(&client, "hurl_list_requests", json!({"filter": "POST"})).await;
    assert_eq!(list["total"], 1, "{text}");
    assert_eq!(list["files"][0]["requests"][0]["name"], "create", "{text}");
    let (_, list, text) = call(&client, "hurl_list_requests", json!({"status": "notRun"})).await;
    assert_eq!(list["total"], 2, "{text}");
    let (err, _, text) = call(&client, "hurl_list_requests", json!({"status": "broken"})).await;
    assert!(err, "{text}");
    client.cancel().await.ok();
}

/// A sync whose source is a shell command runs it only after the person approves,
/// even for the plan.
#[tokio::test(flavor = "multi_thread")]
async fn sync_commands_need_approval() {
    let echo = echo_server();
    let dir = project(
        echo.port,
        json!({"sync": {"sources": [{"name": "api", "command": "echo ran > ran.txt", "from": "openapi.json"}]}}),
    );
    std::fs::write(
        dir.path().join("openapi.json"),
        r#"{"openapi":"3.0.0","info":{"title":"t","version":"1"},"paths":{}}"#,
    )
    .unwrap();
    let client = connect(dir.path(), Agent::new(None, ProtocolVersion::LATEST), &[]).await;
    let (err, _, text) = call(&client, "hurl_sync", json!({})).await;
    assert!(err && text.contains("runs commands"), "{text}");
    assert!(!dir.path().join("ran.txt").exists());
    client.cancel().await.ok();

    let agent = Agent::new(Some(false), ProtocolVersion::V_2025_11_25);
    let client = connect(dir.path(), agent.clone(), &[]).await;
    let (err, _, text) = call(&client, "hurl_sync", json!({})).await;
    assert!(err && text.contains("did not approve"), "{text}");
    assert!(!dir.path().join("ran.txt").exists());
    assert!(agent.messages.lock().unwrap()[0].contains("echo ran > ran.txt"));
    client.cancel().await.ok();

    let client = connect(
        dir.path(),
        Agent::new(Some(true), ProtocolVersion::V_2025_11_25),
        &[],
    )
    .await;
    let (err, _, text) = call(&client, "hurl_sync", json!({})).await;
    assert!(!err, "{text}");
    assert!(dir.path().join("ran.txt").exists());
    client.cancel().await.ok();
}
