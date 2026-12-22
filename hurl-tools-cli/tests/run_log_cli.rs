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
