//! `hurl-tools run --json` with several files: every file's results and its run log.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::process::Command;

use serde_json::Value;

/// Answers every request with 200 and a cookie.
fn server() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            std::thread::spawn(move || {
                let mut reader = BufReader::new(&stream);
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|n| n > 0) && line != "\r\n" {
                    line.clear();
                }
                let _ = (&stream).write_all(
                    b"HTTP/1.1 200 OK\r\nSet-Cookie: sid=1; Path=/\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok",
                );
            });
        }
    });
    url
}

#[test]
fn a_plain_file_after_one_with_hooks_keeps_the_results_of_both() {
    let host = server();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let write = |name: &str, text: &str| std::fs::write(root.join(name), text).unwrap();
    std::fs::create_dir_all(root.join(".hurl/scripts")).unwrap();
    write(
        ".hurl/settings.json",
        &format!(r#"{{"variables":{{"inline":{{"host":"{host}"}}}}}}"#),
    );
    write(
        ".hurl/scripts/sign.js",
        "request.headers.set('X-Sig', '1');\n",
    );
    write(".hurl/scripts/no.js", "skip('not today');\n");
    write(
        "hooked.hurl",
        "# @before sign.js\nGET {{host}}/a\nHTTP 200\n\n# @before no.js\nGET {{host}}/b\nHTTP 200\n",
    );
    write("plain.hurl", "GET {{host}}/c\nHTTP 200\n");
    for files in [["hooked.hurl", "plain.hurl"], ["plain.hurl", "hooked.hurl"]] {
        let out = Command::new(env!("CARGO_BIN_EXE_hurl-tools"))
            .args(["run", "--json"])
            .args(files)
            .current_dir(root)
            .output()
            .unwrap();
        let err = String::from_utf8_lossy(&out.stderr);
        assert!(out.status.success(), "{err}");
        let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
        let got: Vec<_> = doc["files"].as_array().unwrap().iter().collect();
        assert_eq!(got.len(), 2, "{files:?}: {doc}");
        for (file, want) in got.iter().zip(files) {
            assert_eq!(file["filename"], want);
            let n = if want == "hooked.hurl" { 2 } else { 1 };
            assert_eq!(file["entries"].as_array().unwrap().len(), n);
            let steps = file["log"]["steps"].as_array().unwrap();
            let results: Vec<_> = steps.iter().map(|s| s["result"].as_u64()).collect();
            assert_eq!(results, (0..n as u64).map(Some).collect::<Vec<_>>());
        }
    }
}

/// Files with the same name in different folders, one of them running another file.
#[test]
fn files_with_the_same_name_keep_their_own_results_and_history() {
    let host = server();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let write = |name: &str, text: &str| std::fs::write(root.join(name), text).unwrap();
    for d in [".hurl/scripts", "users", "posts"] {
        std::fs::create_dir_all(root.join(d)).unwrap();
    }
    write(
        ".hurl/settings.json",
        &format!(
            r#"{{"variables":{{"inline":{{"host":"{host}"}}}},"scripts":{{"before":["mark.js"]}}}}"#
        ),
    );
    write(
        ".hurl/scripts/mark.js",
        "request.headers.set('X-Mark', String(Math.random()));\n",
    );
    write(
        ".hurl/scripts/nested.js",
        "expect(hurl.run('_one.hurl', { vars: {} }).passed).toBe(true);\n",
    );
    write("_one.hurl", "GET {{host}}/nested\nHTTP 200\n");
    let requests = |path: &str, n: usize| {
        (0..n)
            .map(|i| format!("GET {{{{host}}}}/{path}/{i}\nHTTP 200\n\n"))
            .collect::<String>()
    };
    write("users/list.hurl", &requests("users", 4));
    write(
        "posts/list.hurl",
        &format!("# @before nested.js\n{}", requests("posts", 3)),
    );
    let out = Command::new(env!("CARGO_BIN_EXE_hurl-tools"))
        .args(["run", "--json", "users/list.hurl", "posts/list.hurl"])
        .current_dir(root)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    let doc: Value = serde_json::from_slice(&out.stdout).unwrap();
    let mut marks = std::collections::BTreeSet::new();
    for (i, (name, n)) in [("users", 4), ("posts", 3)].into_iter().enumerate() {
        let entries = doc["files"][i]["entries"].as_array().unwrap();
        assert_eq!(entries.len(), n, "{name}");
        for (k, e) in entries.iter().enumerate() {
            let request = &e["calls"][0]["request"];
            assert!(request["url"]
                .as_str()
                .unwrap()
                .ends_with(&format!("/{name}/{k}")));
            let sent = request["headers"].as_array().unwrap();
            let mark = sent.iter().find(|h| h["name"] == "X-Mark").unwrap();
            marks.insert(mark["value"].as_str().unwrap().to_string());
        }
        let cache = root.join(format!(".hurl/cache/{name}/list.hurl.json"));
        let cache: Value = serde_json::from_slice(&std::fs::read(cache).unwrap()).unwrap();
        assert_eq!(cache["entries"].as_array().unwrap().len(), n, "{name}");

        let history = root.join(format!(".hurl/history/{name}/list.hurl"));
        let trace = std::fs::read_dir(history)
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .find(|p| p.to_string_lossy().ends_with(".trace.jsonl"))
            .unwrap();
        let trace = std::fs::read_to_string(trace).unwrap();
        let steps = trace
            .lines()
            .map(|l| serde_json::from_str::<Value>(l).unwrap())
            .filter_map(|e| e["path"].as_str().map(str::to_string))
            .filter(|p| !p.is_empty())
            .collect::<Vec<_>>();
        assert!(!steps.is_empty());
        let own = format!("{name}/list.hurl#");
        assert!(steps.iter().all(|p| p.starts_with(&own)), "{steps:?}");
    }
    assert_eq!(marks.len(), 7, "each request has its own mark");
}

/// A `@before` script sees the body that is then sent, so it can sign it.
#[test]
fn a_before_script_reads_the_body_as_it_is_sent() {
    let host = server();
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let write = |name: &str, text: &str| std::fs::write(root.join(name), text).unwrap();
    std::fs::create_dir_all(root.join(".hurl/scripts")).unwrap();
    // No files.patterns: `run` finds the file by itself.
    write(
        ".hurl/settings.json",
        r#"{"scripts":{"before":["seen.js"],"after":["same.js"]}}"#,
    );
    write(
        ".hurl/.env",
        &format!("host={host}\nname=a \"b\" \\ c\nn=7\n"),
    );
    write(
        ".hurl/scripts/seen.js",
        "vars.set('seen', request.body.text());\n",
    );
    write(
        ".hurl/scripts/same.js",
        "test('the body sent', () => expect(request.body.text()).toBe(vars.get('seen')));\n",
    );
    let bodies = [
        "```graphql\nquery Q($id: ID!) {\n  user(id: $id) { name(as: \"{{n}}\") }\n}\n\nvariables {\n  \"id\": {{n}}, \"tags\": [ \"{{name}}\", true, null ], \"o\": { }\n}\n```",
        "```graphql\n{ me { name } }\n```",
        "{\n  \"name\": \"{{name}}\" ,\n  \"n\": {{n}}, \"list\": [ 1, { \"a\\u0020b\": \"x\\ty\" } ]\n}",
        "```json\n{ \"n\": {{n}} }\n```",
        "```\nplain {{name}}\n```",
        "`one {{n}}`",
    ];
    let file: String = bodies
        .iter()
        .map(|b| format!("POST {{{{host}}}}/x\n{b}\nHTTP 200\n\n"))
        .collect();
    write("bodies.hurl", &file);
    let out = Command::new(env!("CARGO_BIN_EXE_hurl-tools"))
        .arg("run")
        .current_dir(root)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
}
