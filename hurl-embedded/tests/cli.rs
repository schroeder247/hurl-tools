use std::io::{Read, Write};
use std::net::TcpListener;
use std::process::ExitCode;
use std::thread;

/// Serves `body` with status 200 to every connection, on a random local port.
fn serve(body: &'static str) -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    thread::spawn(move || {
        for stream in listener.incoming() {
            let mut stream = stream.unwrap();
            let mut buf = [0u8; 4096];
            let _ = stream.read(&mut buf);
            let resp = format!(
                "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                body.len(),
                body
            );
            let _ = stream.write_all(resp.as_bytes());
        }
    });
    port
}

fn run_file(content: &str) -> ExitCode {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("t.hurl");
    std::fs::write(&file, content).unwrap();
    hurl_embedded::run_cli(["hurl", "--test", "--no-color", file.to_str().unwrap()])
}

#[test]
fn version_matches_vendored_hurl() {
    assert_eq!(hurl_embedded::HURL_VERSION, "8.1.0");
    assert_eq!(
        hurl_embedded::run_cli(["hurl", "--version"]),
        ExitCode::SUCCESS
    );
}

#[test]
fn passing_asserts_exit_zero() {
    let port = serve("hello");
    let code = run_file(&format!(
        "GET http://127.0.0.1:{port}/\nHTTP 200\n[Asserts]\nbody == \"hello\"\n"
    ));
    assert_eq!(code, ExitCode::SUCCESS);
}

#[test]
fn failing_asserts_exit_four() {
    let port = serve("hello");
    let code = run_file(&format!(
        "GET http://127.0.0.1:{port}/\nHTTP 200\n[Asserts]\nbody == \"nope\"\n"
    ));
    assert_eq!(code, ExitCode::from(4));
}

#[test]
fn bad_option_exits_one() {
    assert_eq!(
        hurl_embedded::run_cli(["hurl", "--no-such-flag"]),
        ExitCode::from(1)
    );
}

#[test]
fn exit_codes_round_trip() {
    assert_eq!(
        hurl_embedded::run_cli(["hurl", "--no-such-flag"]),
        ExitCode::from(1)
    );
}
