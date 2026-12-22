//! `hurl-tools cookies`: the kept cookies, listed and changed by hand.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::Value;

fn cookies(root: &Path, args: &[&str], stdin: &str) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_hurl-tools"))
        .args(["cookies", "--json", "--root"])
        .arg(root)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // The tool may end before it reads this.
    let _ = child.stdin.take().unwrap().write_all(stdin.as_bytes());
    child.wait_with_output().unwrap()
}

fn list(out: Output) -> Vec<Value> {
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    v["cookies"].as_array().unwrap().clone()
}

fn project(jar: &str) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".hurl/cache")).unwrap();
    if !jar.is_empty() {
        let text = format!("# Netscape HTTP Cookie File\n{jar}");
        std::fs::write(dir.path().join(".hurl/cache/cookies.txt"), text).unwrap();
    }
    dir
}

#[test]
fn a_cookie_can_be_added_changed_and_deleted() {
    let dir = project("");
    let root = dir.path();
    assert!(list(cookies(root, &["list"], "")).is_empty());

    let set = ["set", "--", "api.test", "sid", "-"];
    let now = list(cookies(root, &set, "a=b \"c\"\n"));
    assert_eq!(now[0]["value"], "a=b \"c\"");
    assert_eq!(now[0]["path"], "/");
    assert_eq!(now[0]["by"]["kind"], "hand");

    let now = list(cookies(root, &["set", "api.test", "sid", "-2"], ""));
    assert_eq!(now.len(), 1, "changed, not added twice");
    assert_eq!(now[0]["value"], "-2");

    let now = list(cookies(
        root,
        &["delete", "sid", "--domain", "other.test"],
        "",
    ));
    assert_eq!(now.len(), 1, "another domain's cookie stays");
    assert!(list(cookies(root, &["delete", "sid"], "")).is_empty());
}

#[test]
fn a_change_keeps_what_the_server_set() {
    let dir = project("#HttpOnly_.shop.test\tTRUE\t/a\tTRUE\t4102444800\tsid\told\n");
    let args = ["set", "--path", "/a", "--", ".shop.test", "sid", "new"];
    let now = list(cookies(dir.path(), &args, ""));
    assert_eq!(now.len(), 1);
    let c = &now[0];
    assert_eq!(c["value"], "new");
    assert_eq!(c["httpOnly"], true);
    assert_eq!(c["secure"], true);
    assert_eq!(c["includeSubdomains"], true);
    assert_eq!(c["expires"], 4102444800i64);
}

#[test]
fn a_host_and_its_dotted_domain_are_two_cookies() {
    let jar = "shop.test\tFALSE\t/\tFALSE\t0\tsid\thost\n.shop.test\tTRUE\t/\tFALSE\t0\tsid\tall\n";
    let value = |list: &[Value], domain: &str| {
        let found = list.iter().find(|c| c["domain"] == domain);
        found.map(|c| c["value"].as_str().unwrap().to_string())
    };
    let dir = project(jar);
    let now = list(cookies(dir.path(), &["set", ".shop.test", "sid", "x"], ""));
    assert_eq!(value(&now, "shop.test").as_deref(), Some("host"));
    assert_eq!(value(&now, ".shop.test").as_deref(), Some("x"));
    let args = ["delete", "sid", "--domain", "shop.test"];
    let now = list(cookies(dir.path(), &args, ""));
    assert_eq!(value(&now, "shop.test"), None);
    assert_eq!(value(&now, ".shop.test").as_deref(), Some("x"));
}

#[test]
fn a_cookie_that_would_break_the_jar_is_refused() {
    let dir = project("");
    for (domain, name, value) in [
        ("a.test", "sid", "one\ttwo"),
        ("a.test", "sid", "one\nb.test\tTRUE"),
        ("a.test", "sid", "a; b=c"),
        ("a.test", "a=b", "x"),
        ("http://a.test", "sid", "x"),
        ("", "sid", "x"),
        ("a.test", "", "x"),
    ] {
        let out = cookies(dir.path(), &["set", "--", domain, name, "-"], value);
        assert!(!out.status.success(), "{domain} {name} {value}");
    }
    assert!(list(cookies(dir.path(), &["list"], "")).is_empty());
}
