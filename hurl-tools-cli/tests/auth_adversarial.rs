//! Trying to break auth: hostile token servers, injection through tokens and settings,
//! a corrupted or unwritable token cache, runs racing each other, and junk on the
//! sign-in redirect listener. Each must fail clearly (or carry on), never crash, hang,
//! leak a credential or let a server add headers.

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::Path;
use std::process::{Command, Stdio};
use std::sync::{Arc, Mutex};

use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_hurl-tools");

/// Requests the API saw, by path, with their headers.
type Seen = Arc<Mutex<Vec<(String, BTreeMap<String, String>)>>>;

fn read_head(stream: &TcpStream) -> Option<(String, BTreeMap<String, String>)> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let target = line.split_whitespace().nth(1)?.to_string();
    let mut headers = BTreeMap::new();
    let mut len = 0usize;
    loop {
        let mut h = String::new();
        if reader.read_line(&mut h).ok()? == 0 {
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
            headers.insert(k.to_ascii_lowercase(), v.trim().to_string());
        }
    }
    let mut body = vec![0; len];
    let _ = reader.read_exact(&mut body);
    Some((target, headers))
}

/// A token server that misbehaves in the way its path says, and an echoing API.
fn hostile() -> (String, Seen) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let seen: Seen = Arc::default();
    let s2 = seen.clone();
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let s2 = s2.clone();
            std::thread::spawn(move || {
                let Some((target, headers)) = read_head(&stream) else {
                    return;
                };
                let mut s = stream;
                let send = |s: &mut TcpStream, ctype: &str, body: &str| {
                    let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                };
                match target.as_str() {
                    "/crlf/token" => send(
                        &mut s,
                        "application/json",
                        r#"{"access_token":"abc\r\nX-Evil: 1","expires_in":3600}"#,
                    ),
                    "/html/token" => send(
                        &mut s,
                        "text/html",
                        "<html><body>Sign in to continue</body></html>",
                    ),
                    "/empty/token" => send(
                        &mut s,
                        "application/json",
                        r#"{"access_token":"","expires_in":3600}"#,
                    ),
                    "/expiry/token" => send(
                        &mut s,
                        "application/json",
                        r#"{"access_token":"big-expiry-tok","expires_in":1e300}"#,
                    ),
                    "/neg/token" => send(
                        &mut s,
                        "application/json",
                        r#"{"access_token":"neg-tok","expires_in":-5}"#,
                    ),
                    "/braces/token" => send(
                        &mut s,
                        "application/json",
                        r#"{"access_token":"x{{host}}y","expires_in":3600}"#,
                    ),
                    "/ok/token" => {
                        std::thread::sleep(std::time::Duration::from_millis(50));
                        send(
                            &mut s,
                            "application/json",
                            r#"{"access_token":"ok-SECRET-tok","expires_in":3600}"#,
                        )
                    }
                    "/huge/token" => {
                        let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nConnection: close\r\n\r\n{{\"access_token\":\"");
                        let chunk = vec![b'a'; 64 * 1024];
                        for _ in 0..(8 * 16) {
                            if s.write_all(&chunk).is_err() {
                                return;
                            }
                        }
                        let _ = s.write_all(b"\"}");
                    }
                    _ => {
                        s2.lock().unwrap().push((target.clone(), headers.clone()));
                        let body = json!({"target": target, "headers": headers}).to_string();
                        send(&mut s, "application/json", &body);
                    }
                }
            });
        }
    });
    (format!("http://{addr}"), seen)
}

fn project(settings: Value, file: &str) -> tempfile::TempDir {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join(".hurl")).unwrap();
    std::fs::create_dir_all(tmp.path().join(".git")).unwrap();
    std::fs::write(tmp.path().join(".hurl/settings.json"), settings.to_string()).unwrap();
    std::fs::write(tmp.path().join("api.hurl"), file).unwrap();
    tmp
}

fn oauth(host: &str, path: &str) -> Value {
    json!({
        "variables": {"inline": {"host": host}},
        "auth": {"method": "oauth2", "tokenUrl": format!("{host}/{path}/token"), "clientId": "app", "clientSecret": "cs"}
    })
}

fn run(root: &Path) -> (i32, String) {
    let out = Command::new(BIN)
        .args(["run", "api.hurl"])
        .current_dir(root)
        .env_remove("CI")
        .stdin(Stdio::null())
        .output()
        .unwrap();
    (
        out.status.code().unwrap_or(-1),
        format!(
            "{}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        ),
    )
}

const GET: &str = "GET {{host}}/api/x\nHTTP 200\n";

/// Fails without a crash (Rust's panic exit code is 101) and says `want`.
fn fails_with(code: i32, out: &str, want: &str) {
    assert!(code != 0 && code != 101, "exit {code}: {out}");
    assert!(out.contains(want), "expected {want:?} in: {out}");
    assert!(!out.contains("panicked"), "{out}");
}

#[test]
fn a_token_with_a_line_break_cannot_add_headers() {
    let (host, seen) = hostile();
    let p = project(oauth(&host, "crlf"), GET);
    let (code, out) = run(p.path());
    fails_with(code, &out, "line break");
    assert!(seen.lock().unwrap().is_empty(), "no request may be sent");
}

#[test]
fn a_login_page_or_an_empty_token_is_a_clear_error() {
    let (host, _) = hostile();
    let (code, out) = run(project(oauth(&host, "html"), GET).path());
    fails_with(code, &out, "token request");
    assert!(
        out.contains("Sign in to continue"),
        "shows what came back: {out}"
    );
    let (code, out) = run(project(oauth(&host, "empty"), GET).path());
    fails_with(code, &out, "token request");
}

#[test]
fn an_endless_token_response_is_cut_off() {
    let (host, _) = hostile();
    let (code, out) = run(project(oauth(&host, "huge"), GET).path());
    fails_with(code, &out, "larger than");
}

#[test]
fn absurd_expiry_values_do_not_crash() {
    let (host, _) = hostile();
    for path in ["expiry", "neg"] {
        let (code, out) = run(project(oauth(&host, path), GET).path());
        assert_eq!(code, 0, "{path}: {out}");
    }
}

#[test]
fn braces_in_a_token_are_sent_as_they_are() {
    let (host, seen) = hostile();
    let (code, out) = run(project(oauth(&host, "braces"), GET).path());
    assert_eq!(code, 0, "{out}");
    let seen = seen.lock().unwrap();
    assert_eq!(seen[0].1["authorization"], "Bearer x{{host}}y");
}

#[test]
fn settings_cannot_read_local_files_or_inject_header_names() {
    let (host, _) = hostile();
    let mut s = oauth(&host, "ok");
    s["auth"]["tokenUrl"] = json!("file:///etc/passwd");
    let (code, out) = run(project(s, GET).path());
    fails_with(code, &out, "must be an http(s) URL");

    let s = json!({"variables": {"inline": {"host": host}}, "auth": {"method": "bearer", "token": "t", "apply": {"header": "X-A: b\r\nX-Evil"}}});
    let (code, out) = run(project(s, GET).path());
    fails_with(code, &out, "not a valid header name");

    let s = json!({"auth": {"method": "kerberos"}});
    let (code, out) = run(project(s, GET).path());
    fails_with(code, &out, "unknown auth method");
    let s = json!({"auth": ["bearer"]});
    let (code, out) = run(project(s, GET).path());
    fails_with(code, &out, "must be an object");
}

#[test]
fn a_missing_secret_says_how_to_set_it() {
    let s = json!({"auth": {"method": "bearer", "token": {"secret": "api_token"}}});
    let (code, out) = run(project(s, GET).path());
    fails_with(code, &out, "HURL_SECRET_api_token");
}

#[test]
fn a_corrupt_or_unwritable_token_cache_costs_a_new_token_not_the_run() {
    let (host, seen) = hostile();
    let p = project(oauth(&host, "ok"), GET);
    // Corrupt: every cache file is garbage.
    let (code, out) = run(p.path());
    assert_eq!(code, 0, "{out}");
    for e in std::fs::read_dir(p.path().join(".hurl/cache/auth"))
        .unwrap()
        .flatten()
    {
        if e.path().extension().is_some_and(|x| x == "json") {
            std::fs::write(e.path(), "{not json").unwrap();
        }
    }
    let (code, out) = run(p.path());
    assert_eq!(code, 0, "{out}");
    // Unwritable: the cache folder is a file.
    std::fs::remove_dir_all(p.path().join(".hurl/cache/auth")).unwrap();
    std::fs::write(p.path().join(".hurl/cache/auth"), "").unwrap();
    let (code, out) = run(p.path());
    assert_eq!(code, 0, "{out}");
    assert!(out.contains("could not cache the auth token"), "{out}");
    assert_eq!(seen.lock().unwrap().len(), 3);
}

#[test]
fn runs_racing_for_the_token_all_succeed_and_leave_a_readable_cache() {
    let (host, _) = hostile();
    let p = project(oauth(&host, "ok"), GET);
    let root = p.path().to_path_buf();
    let handles: Vec<_> = (0..6)
        .map(|_| {
            let root = root.clone();
            std::thread::spawn(move || run(&root))
        })
        .collect();
    for h in handles {
        let (code, out) = h.join().unwrap();
        assert_eq!(code, 0, "{out}");
        assert!(!out.contains("ok-SECRET-tok"));
    }
    let files: Vec<_> = std::fs::read_dir(root.join(".hurl/cache/auth"))
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    assert_eq!(files.len(), 1, "one token file, no leftovers: {files:?}");
    let t: Value = serde_json::from_str(&std::fs::read_to_string(&files[0]).unwrap()).unwrap();
    assert_eq!(t["accessToken"], "ok-SECRET-tok");
}

#[test]
fn junk_on_the_redirect_listener_is_ignored_until_the_real_redirect() {
    let (host, _) = hostile();
    let p = project(
        json!({"auth": {"method": "oauth2", "flow": "authorizationCode", "authorizationUrl": format!("{host}/authorize"), "tokenUrl": format!("{host}/ok/token"), "clientId": "public"}}),
        GET,
    );
    let mut child = Command::new(BIN)
        .args(["auth", "login", "--json"])
        .current_dir(p.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let open: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    let redirect = open["redirectUri"].as_str().unwrap().to_string();
    let url = open["url"].as_str().unwrap();
    let state = url
        .split("state=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .to_string();
    let hostport = redirect
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap()
        .to_string();
    let send = |raw: &[u8]| {
        let mut s = TcpStream::connect(&hostport).unwrap();
        let _ = s.write_all(raw);
        let mut out = String::new();
        let _ = s.read_to_string(&mut out);
        out
    };
    // Garbage, a forged state, a favicon, then the real redirect.
    send(b"\x00\x01\x02 not http\r\n\r\n");
    assert!(send(b"GET /callback?code=evil&state=forged HTTP/1.1\r\n\r\n").contains("404"));
    assert!(send(b"GET /favicon.ico HTTP/1.1\r\n\r\n").contains("404"));
    let page = send(format!("GET /callback?code=good&state={state} HTTP/1.1\r\n\r\n").as_bytes());
    assert!(page.contains("Signed in"), "{page}");
    let result: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    assert_eq!(result["result"]["state"], "valid", "{result}");
    assert!(child.wait().unwrap().success());
}

#[test]
fn an_error_on_the_redirect_is_shown_escaped() {
    let (host, _) = hostile();
    let p = project(
        json!({"auth": {"method": "oauth2", "flow": "authorizationCode", "authorizationUrl": format!("{host}/authorize"), "tokenUrl": format!("{host}/ok/token"), "clientId": "public"}}),
        GET,
    );
    let mut child = Command::new(BIN)
        .args(["auth", "login", "--json"])
        .current_dir(p.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
    let open: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    let hostport = open["redirectUri"]
        .as_str()
        .unwrap()
        .trim_start_matches("http://")
        .split('/')
        .next()
        .unwrap()
        .to_string();
    let state = open["url"]
        .as_str()
        .unwrap()
        .split("state=")
        .nth(1)
        .unwrap()
        .split('&')
        .next()
        .unwrap()
        .to_string();
    // An error without our state is ignored: another program can't end the sign-in.
    let mut forged = TcpStream::connect(&hostport).unwrap();
    forged
        .write_all(b"GET /callback?error=access_denied HTTP/1.1\r\n\r\n")
        .unwrap();
    let mut answer = String::new();
    forged.read_to_string(&mut answer).unwrap();
    assert!(answer.contains("404"), "{answer}");
    let mut s = TcpStream::connect(&hostport).unwrap();
    s.write_all(format!("GET /callback?state={state}&error=access_denied&error_description=%3Cscript%3Ealert(1)%3C%2Fscript%3E HTTP/1.1\r\n\r\n").as_bytes()).unwrap();
    let mut page = String::new();
    s.read_to_string(&mut page).unwrap();
    assert!(
        page.contains("&lt;script&gt;") && !page.contains("<script>"),
        "{page}"
    );
    let err: Value = serde_json::from_str(&lines.next().unwrap().unwrap()).unwrap();
    assert_eq!(err["event"], "error");
    assert!(err["message"].as_str().unwrap().contains("access_denied"));
    assert!(!child.wait().unwrap().success());
}
