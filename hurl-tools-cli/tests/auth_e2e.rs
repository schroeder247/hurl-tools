//! Auth end to end: a local OAuth 2 provider and API, `hurl-tools run` with `"auth"` in
//! settings, and `hurl-tools auth login` for the flows that need a person.
//!
//! Checks that tokens are fetched once, cached, refreshed, put on every request (but not
//! on requests with their own credentials or `# @auth none`), and never appear unmasked
//! in output, the results cache or history.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use base64::Engine;
use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_hurl-tools");

#[derive(Default)]
struct Provider {
    /// Token requests by grant type.
    grants: BTreeMap<String, u32>,
    challenge: Option<String>,
    device_polls: u32,
    next: u32,
}

struct Request {
    target: String,
    headers: BTreeMap<String, String>,
    body: String,
}

fn read_request(stream: &TcpStream) -> Option<Request> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let target = line.split_whitespace().nth(1)?.to_string();
    let mut headers = BTreeMap::new();
    let mut len = 0;
    loop {
        let mut h = String::new();
        reader.read_line(&mut h).ok()?;
        let h = h.trim_end();
        if h.is_empty() {
            break;
        }
        if let Some((k, v)) = h.split_once(':') {
            let k = k.to_ascii_lowercase();
            if k == "content-length" {
                len = v.trim().parse().unwrap_or(0);
            }
            // Duplicates would show as "a, b": a test can see a header sent twice.
            headers
                .entry(k)
                .and_modify(|e: &mut String| {
                    e.push_str(", ");
                    e.push_str(v.trim())
                })
                .or_insert_with(|| v.trim().to_string());
        }
    }
    let mut body = vec![0; len];
    reader.read_exact(&mut body).ok()?;
    Some(Request {
        target,
        headers,
        body: String::from_utf8_lossy(&body).into_owned(),
    })
}

fn form(s: &str) -> BTreeMap<String, String> {
    s.split('&')
        .filter_map(|p| p.split_once('='))
        .map(|(k, v)| (k.to_string(), urldecode(v)))
        .collect()
}

fn urldecode(s: &str) -> String {
    let s = s.replace('+', " ");
    let mut out = Vec::new();
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Ok(v) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn respond(mut s: TcpStream, code: u16, extra: &str, body: &str) {
    let _ = write!(
        s,
        "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\n{extra}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
}

/// An OAuth 2 provider (`/token`, `/authorize`, `/device`) and an API that echoes each
/// request (`/api/...`).
fn provider() -> (String, Arc<Mutex<Provider>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let state = Arc::new(Mutex::new(Provider::default()));
    let st = state.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let Some(req) = read_request(&stream) else {
                continue;
            };
            let (path, query) = req
                .target
                .split_once('?')
                .unwrap_or((req.target.as_str(), ""));
            let mut p = st.lock().unwrap();
            match path {
                "/token" => {
                    let f = form(&req.body);
                    let grant = f.get("grant_type").cloned().unwrap_or_default();
                    *p.grants.entry(grant.clone()).or_default() += 1;
                    p.next += 1;
                    let n = p.next;
                    // Confidential clients: app/cs by Basic or in the body.
                    let basic = req
                        .headers
                        .get("authorization")
                        .and_then(|a| a.strip_prefix("Basic "))
                        .and_then(|b| base64::engine::general_purpose::STANDARD.decode(b).ok())
                        .map(|b| String::from_utf8_lossy(&b).into_owned());
                    let client_ok = basic.as_deref() == Some("app:cs")
                        || (f.get("client_id").map(String::as_str) == Some("app")
                            && f.get("client_secret").map(String::as_str) == Some("cs"))
                        || f.get("client_id").map(String::as_str) == Some("public");
                    if !client_ok {
                        respond(stream, 401, "", r#"{"error":"invalid_client"}"#);
                        continue;
                    }
                    let body = match grant.as_str() {
                        "client_credentials" => {
                            json!({"access_token": format!("cc-SECRET-{n}"), "token_type": "Bearer", "expires_in": 3600, "scope": f.get("scope")})
                        }
                        "password" if f.get("password").map(String::as_str) == Some("pw") => {
                            // Expires at once: the next run refreshes it.
                            json!({"access_token": format!("pw-SECRET-{n}"), "expires_in": 1, "refresh_token": "rt-1"})
                        }
                        "refresh_token"
                            if f.get("refresh_token").map(String::as_str) == Some("rt-1") =>
                        {
                            json!({"access_token": format!("rf-SECRET-{n}"), "expires_in": 3600})
                        }
                        "authorization_code" => {
                            let verifier = f.get("code_verifier").cloned().unwrap_or_default();
                            let challenge = {
                                use sha2::Digest;
                                base64::engine::general_purpose::URL_SAFE_NO_PAD
                                    .encode(sha2::Sha256::digest(verifier.as_bytes()))
                            };
                            if f.get("code").map(String::as_str) != Some("code-1")
                                || p.challenge.as_deref() != Some(challenge.as_str())
                            {
                                respond(
                                    stream,
                                    400,
                                    "",
                                    r#"{"error":"invalid_grant","error_description":"bad code or PKCE verifier"}"#,
                                );
                                continue;
                            }
                            json!({"access_token": format!("ac-SECRET-{n}"), "expires_in": 3600, "refresh_token": "rt-1"})
                        }
                        "urn:ietf:params:oauth:grant-type:device_code" => {
                            p.device_polls += 1;
                            if p.device_polls < 2 {
                                respond(stream, 400, "", r#"{"error":"authorization_pending"}"#);
                                continue;
                            }
                            json!({"access_token": format!("dv-SECRET-{n}"), "expires_in": 3600})
                        }
                        _ => {
                            respond(stream, 400, "", r#"{"error":"invalid_grant"}"#);
                            continue;
                        }
                    };
                    respond(stream, 200, "", &body.to_string());
                }
                "/authorize" => {
                    let q = form(query);
                    p.challenge = q.get("code_challenge").cloned();
                    let loc = format!(
                        "{}?code=code-1&state={}",
                        q["redirect_uri"],
                        q.get("state").cloned().unwrap_or_default()
                    );
                    respond(stream, 302, &format!("Location: {loc}\r\n"), "");
                }
                "/device" => {
                    let body = json!({"device_code": "d1", "user_code": "ABCD-1234", "verification_uri": format!("http://{addr}/verify"), "interval": 1, "expires_in": 60});
                    respond(stream, 200, "", &body.to_string());
                }
                _ => {
                    let body = json!({"target": req.target, "headers": req.headers});
                    respond(stream, 200, "", &body.to_string());
                }
            }
        }
    });
    (format!("http://{addr}"), state)
}

fn project(settings: Value, files: &[(&str, &str)]) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join(".hurl")).unwrap();
    // A repository root, so levels stop here.
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::write(
        root.join(".hurl/settings.json"),
        serde_json::to_string_pretty(&settings).unwrap(),
    )
    .unwrap();
    for (name, content) in files {
        std::fs::write(root.join(name), content).unwrap();
    }
    tmp
}

fn run(root: &Path, args: &[&str]) -> (i32, String, String) {
    let out = Command::new(BIN)
        .arg("run")
        .args(args)
        .current_dir(root)
        .env("HURL_SECRET_cs", "cs")
        .env("HURL_SECRET_pw", "pw")
        .env_remove("CI")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// Every file under `dir` except the token cache, as text.
fn all_text(dir: &Path) -> String {
    let mut out = String::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.ends_with("auth") && p.parent().is_some_and(|q| q.ends_with("cache")) {
                continue;
            }
            if p.is_dir() {
                stack.push(p);
            } else if let Ok(t) = std::fs::read_to_string(&p) {
                out.push_str(&t);
            }
        }
    }
    out
}

const API_FILE: &str = r#"GET {{host}}/api/one
HTTP 200
[Asserts]
jsonpath "$.headers.authorization" startsWith "Bearer "
jsonpath "$.headers.authorization" not contains ","

# @auth none
GET {{host}}/api/public
HTTP 200
[Asserts]
jsonpath "$.headers.authorization" not exists

GET {{host}}/api/own
Authorization: Bearer mine
HTTP 200
[Asserts]
jsonpath "$.headers.authorization" == "Bearer mine"
"#;

#[test]
fn client_credentials_token_is_fetched_once_and_masked_everywhere() {
    let (host, state) = provider();
    let p = project(
        json!({
            "variables": {"inline": {"host": host, "client_id": "app"}},
            "auth": {
                "method": "oauth2",
                "flow": "clientCredentials",
                "tokenUrl": "{{host}}/token",
                "clientId": "{{client_id}}",
                "clientSecret": {"secret": "cs"},
                "scopes": ["orders:read"]
            }
        }),
        &[("api.hurl", API_FILE)],
    );
    let (code, out, err) = run(p.path(), &["--json", "api.hurl"]);
    assert_eq!(code, 0, "stdout: {out}\nstderr: {err}");
    let (code, out2, err2) = run(p.path(), &["api.hurl", "--verbose"]);
    assert_eq!(code, 0, "stdout: {out2}\nstderr: {err2}");
    assert_eq!(
        state.lock().unwrap().grants.get("client_credentials"),
        Some(&1),
        "the second run reuses the cached token"
    );

    // Never unmasked in output, results, the cache or history.
    for text in [&out, &err, &out2, &err2, &all_text(&p.path().join(".hurl"))] {
        assert!(!text.contains("cc-SECRET-1"), "token leaked in: {text}");
    }
    // The token cache itself is private and ignored by git.
    let auth_dir = p.path().join(".hurl/cache/auth");
    assert!(std::fs::read_to_string(auth_dir.join(".gitignore"))
        .unwrap()
        .contains('*'));

    // Status reads the cache without fetching.
    let st = Command::new(BIN)
        .args(["auth", "status", "--json"])
        .current_dir(p.path())
        .env("HURL_SECRET_cs", "cs")
        .output()
        .unwrap();
    let st: Value = serde_json::from_slice(&st.stdout).unwrap();
    assert_eq!(st["result"]["state"], "valid", "{st}");
    assert_eq!(st["result"]["method"], "oauth2");
    assert!(!st.to_string().contains("cc-SECRET"));

    // Logout forgets it; the next run fetches a new one.
    let out = Command::new(BIN)
        .args(["auth", "logout"])
        .current_dir(p.path())
        .env("HURL_SECRET_cs", "cs")
        .output()
        .unwrap();
    assert!(out.status.success());
    let (code, _, err) = run(p.path(), &["api.hurl"]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        state.lock().unwrap().grants.get("client_credentials"),
        Some(&2)
    );
}

#[test]
fn password_flow_refreshes_an_expired_token() {
    let (host, state) = provider();
    let p = project(
        json!({
            "variables": {"inline": {"host": host}},
            "auth": {
                "method": "oauth2",
                "flow": "password",
                "tokenUrl": "{{host}}/token",
                "clientId": "app",
                "clientSecret": {"secret": "cs"},
                "clientAuth": "body",
                "username": "ada",
                "password": {"secret": "pw"}
            }
        }),
        &[("api.hurl", "GET {{host}}/api/x\nHTTP 200\n[Asserts]\njsonpath \"$.headers.authorization\" startsWith \"Bearer \"\n")],
    );
    let (code, _, err) = run(p.path(), &["api.hurl"]);
    assert_eq!(code, 0, "{err}");
    let (code, _, err) = run(p.path(), &["api.hurl"]);
    assert_eq!(code, 0, "{err}");
    let s = state.lock().unwrap();
    assert_eq!(s.grants.get("password"), Some(&1));
    assert_eq!(
        s.grants.get("refresh_token"),
        Some(&1),
        "the expired token was refreshed"
    );
}

#[test]
fn profiles_switch_methods_and_api_keys_go_in_the_query() {
    let (host, _) = provider();
    let p = project(
        json!({
            "variables": {"inline": {"host": host}},
            "auth": {"method": "bearer", "token": {"secret": "pw"}},
            "profiles": {
                "keys": {"auth": {"method": "apiKey", "in": "query", "name": "key", "value": {"secret": "cs"}}}
            }
        }),
        &[
            ("bearer.hurl", "GET {{host}}/api/b\nHTTP 200\n[Asserts]\njsonpath \"$.headers.authorization\" == \"Bearer {{hurl_auth_token}}\"\n"),
            ("key.hurl", "GET {{host}}/api/k?x=1\nHTTP 200\n[Asserts]\njsonpath \"$.target\" contains \"key=cs\"\njsonpath \"$.headers.authorization\" not exists\n\n# @auth none\nGET {{host}}/api/open\nHTTP 200\n[Asserts]\njsonpath \"$.target\" not contains \"key=\"\n"),
        ],
    );
    let (code, out, err) = run(p.path(), &["bearer.hurl"]);
    assert_eq!(code, 0, "{out}{err}");
    let (code, out, err) = run(p.path(), &["--profile", "keys", "--json", "key.hurl"]);
    assert_eq!(code, 0, "{out}{err}");
    assert!(
        !out.contains("key=cs"),
        "the key is masked in results: {out}"
    );
}

#[test]
fn interactive_flows_say_to_sign_in_first() {
    let (host, _) = provider();
    let p = project(
        json!({
            "variables": {"inline": {"host": host}},
            "auth": {"method": "oauth2", "flow": "authorizationCode", "authorizationUrl": "{{host}}/authorize", "tokenUrl": "{{host}}/token", "clientId": "public"}
        }),
        &[("api.hurl", "GET {{host}}/api/x\n")],
    );
    let (code, _, err) = run(p.path(), &["api.hurl"]);
    assert_ne!(code, 0);
    assert!(
        err.contains("Sign In") && err.contains("hurl-tools auth login"),
        "{err}"
    );
}

/// Runs `hurl-tools auth login --json`, acting as the browser for each sign-in step.
fn login(root: &Path, browser: impl Fn(&Value)) -> Value {
    let mut child = Command::new(BIN)
        .args(["auth", "login", "--json"])
        .current_dir(root)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let stdout = child.stdout.take().unwrap();
    let mut result = Value::Null;
    for line in BufReader::new(stdout).lines() {
        let v: Value = serde_json::from_str(&line.unwrap()).unwrap();
        match v["event"].as_str() {
            Some("result") | Some("error") => result = v,
            _ => browser(&v),
        }
    }
    child.wait().unwrap();
    result
}

/// GETs `url` and returns the Location header (curl is not needed: plain HTTP/1.1).
fn get(url: &str) -> (u16, Option<String>) {
    let rest = url.strip_prefix("http://").unwrap();
    let (hostport, path) = rest
        .split_once('/')
        .map(|(h, p)| (h, format!("/{p}")))
        .unwrap_or((rest, "/".into()));
    let mut s = TcpStream::connect(hostport).unwrap();
    write!(
        s,
        "GET {path} HTTP/1.1\r\nHost: {hostport}\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut text = String::new();
    s.read_to_string(&mut text).unwrap();
    let code = text
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    let loc = text
        .lines()
        .find_map(|l| l.strip_prefix("Location: ").map(|v| v.trim().to_string()));
    (code, loc)
}

#[test]
fn authorization_code_with_pkce_signs_in_through_the_loopback_redirect() {
    let (host, state) = provider();
    let p = project(
        json!({
            "variables": {"inline": {"host": host}},
            "auth": {"method": "oauth2", "flow": "authorizationCode", "authorizationUrl": "{{host}}/authorize", "tokenUrl": "{{host}}/token", "clientId": "public", "scopes": ["openid"]}
        }),
        &[("api.hurl", "GET {{host}}/api/x\nHTTP 200\n[Asserts]\njsonpath \"$.headers.authorization\" startsWith \"Bearer ac-\"\n")],
    );
    let result = login(p.path(), |ev| {
        assert_eq!(ev["event"], "open");
        let url = ev["url"].as_str().unwrap();
        assert!(url.contains("code_challenge_method=S256"));
        // The provider redirects the browser to the loopback listener.
        let (code, loc) = get(url);
        assert_eq!(code, 302);
        let (code, _) = get(&loc.unwrap());
        assert_eq!(code, 200);
    });
    assert_eq!(result["result"]["state"], "valid", "{result}");
    assert_eq!(
        state.lock().unwrap().grants.get("authorization_code"),
        Some(&1)
    );
    // Runs use the cached token without a browser.
    let (code, out, err) = run(p.path(), &["api.hurl"]);
    assert_eq!(code, 0, "{out}{err}");
}

#[test]
fn device_code_shows_the_code_and_polls_until_signed_in() {
    let (host, state) = provider();
    let p = project(
        json!({
            "variables": {"inline": {"host": host}},
            "auth": {"method": "oauth2", "flow": "deviceCode", "deviceAuthorizationUrl": "{{host}}/device", "tokenUrl": "{{host}}/token", "clientId": "public"}
        }),
        &[],
    );
    let seen = Mutex::new(Vec::new());
    let result = login(p.path(), |ev| seen.lock().unwrap().push(ev.clone()));
    let seen = seen.into_inner().unwrap();
    assert_eq!(seen[0]["event"], "device");
    assert_eq!(seen[0]["userCode"], "ABCD-1234");
    assert_eq!(result["result"]["state"], "valid", "{result}");
    assert_eq!(state.lock().unwrap().device_polls, 2);
}
