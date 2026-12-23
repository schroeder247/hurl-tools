//! Runs, the debugger and the editor give a variable the same value, whatever defines it,
//! and the CLI sees the same project as they do. End to end with the `hurl-tools` binary.

use serde_json::{json, Value};
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::{Arc, Mutex};

const BIN: &str = env!("CARGO_BIN_EXE_hurl-tools");

/// Answers every request with `{"v": "captured"}` and keeps its path.
struct Api {
    url: String,
    paths: Arc<Mutex<Vec<String>>>,
}

impl Api {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let paths = Arc::new(Mutex::new(Vec::new()));
        let seen = paths.clone();
        std::thread::spawn(move || {
            for mut stream in listener.incoming().flatten() {
                let mut lines = BufReader::new(stream.try_clone().unwrap())
                    .lines()
                    .map_while(Result::ok)
                    .take_while(|l| !l.is_empty());
                let first = lines.next().unwrap_or_default();
                let path = first.split_whitespace().nth(1).unwrap_or("/");
                seen.lock().unwrap().push(path.to_string());
                lines.for_each(drop);
                let body = r#"{"v": "captured"}"#;
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
            }
        });
        Self { url, paths }
    }

    /// The paths asked for since the last call.
    fn take(&self) -> Vec<String> {
        std::mem::take(&mut self.paths.lock().unwrap())
    }
}

/// A repository with `files`, and a project in its folder `api`.
fn repository(files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let top = dir.path().canonicalize().unwrap();
    std::fs::create_dir_all(top.join(".git")).unwrap();
    std::fs::create_dir_all(top.join("api/.hurl")).unwrap();
    for (name, text) in files {
        write(&top, name, text);
    }
    (dir, top)
}

fn write(top: &Path, name: &str, text: &str) {
    let path = top.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

fn command(dir: &Path) -> Command {
    let mut cmd = Command::new(BIN);
    cmd.current_dir(dir)
        .env("NO_PROXY", "127.0.0.1")
        .env("NO_COLOR", "1")
        .env_remove("HURL_ENV");
    cmd
}

/// Exit code, then everything it printed.
fn cli(dir: &Path, args: &[&str]) -> (i32, String) {
    let out = command(dir).args(args).output().unwrap();
    let text = [out.stdout, out.stderr].concat();
    let text = String::from_utf8_lossy(&text).into_owned();
    (out.status.code().unwrap_or(-1), text)
}

/// `hurl-tools lsp` or `hurl-tools dap`, which take the same framing.
struct Server {
    child: Child,
    stdout: BufReader<ChildStdout>,
}

impl Server {
    fn start(mode: &str, dir: &Path) -> Self {
        let mut child = command(dir)
            .arg(mode)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let stdout = BufReader::new(child.stdout.take().unwrap());
        Self { child, stdout }
    }

    fn send(&mut self, message: Value) {
        let text = message.to_string();
        let stdin = self.child.stdin.as_mut().unwrap();
        write!(stdin, "Content-Length: {}\r\n\r\n{text}", text.len()).unwrap();
        stdin.flush().unwrap();
    }

    /// Reads up to the message that `is` picks.
    fn wait(&mut self, is: impl Fn(&Value) -> bool) -> Value {
        loop {
            let mut len = 0;
            loop {
                let mut line = String::new();
                assert!(self.stdout.read_line(&mut line).unwrap() > 0, "it ended");
                match line.trim().split_once(": ") {
                    Some(("Content-Length", n)) => len = n.parse().unwrap(),
                    Some(_) => {}
                    None => break,
                }
            }
            let mut buf = vec![0; len];
            self.stdout.read_exact(&mut buf).unwrap();
            let message: Value = serde_json::from_slice(&buf).unwrap();
            if is(&message) {
                return message;
            }
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// The value the editor shows for `v` in the project at `root`.
fn in_editor(root: &Path, profile: Option<&str>) -> String {
    let mut lsp = Server::start("lsp", root);
    let rpc =
        |method: &str, params: Value| json!({"jsonrpc": "2.0", "method": method, "params": params});
    let ask = |id: i64, method: &str, params: Value| {
        let mut m = rpc(method, params);
        m["id"] = id.into();
        m
    };
    let uri = format!("file://{}", root.display());
    lsp.send(ask(
        1,
        "initialize",
        json!({"capabilities": {}, "rootUri": uri}),
    ));
    lsp.wait(|m| m["id"] == 1 && m.get("method").is_none());
    lsp.send(rpc("initialized", json!({})));
    lsp.send(rpc(
        "hurl/activeProfile",
        json!({"root": root, "profile": profile}),
    ));
    lsp.send(ask(2, "hurl/variables", json!({"root": root})));
    let answer = lsp.wait(|m| m["id"] == 2 && m.get("method").is_none());
    let variables = answer["result"]["variables"].as_array().unwrap();
    let v = variables.iter().find(|v| v["name"] == "v").unwrap();
    v["sources"][0]["value"].as_str().unwrap().to_string()
}

fn debug(root: &Path, file: &str, profile: Option<&str>) {
    let mut dap = Server::start("dap", root);
    let program = root.join(file);
    let steps = [
        ("initialize", json!({"adapterID": "hurl"})),
        ("launch", json!({"program": program, "profile": profile})),
        ("configurationDone", json!({})),
    ];
    for (seq, (name, arguments)) in steps.into_iter().enumerate() {
        dap.send(
            json!({"seq": seq + 1, "type": "request", "command": name, "arguments": arguments}),
        );
    }
    dap.wait(|m| m["event"] == "terminated");
}

#[cfg(unix)]
#[test]
fn a_run_the_debugger_and_the_editor_agree_on_every_value() {
    let api = Api::start();
    let named = r#"{"variables": {"files": ["vars.env"]}}"#;
    let inline = r#"{"variables": {"inline": {"v": "settings"}}}"#;
    let profile = r#"{"profiles": {"dev": {"variables": {"v": "profile"}}}}"#;
    let cache = ("api/.hurl/.env.cache", "v=\"cached\"\n");
    let env = ("api/.hurl/.env", "v=env\n");
    let other = ("api/.hurl/.env", "other=1\n");
    let vars = ("api/vars.env", "v=file\n");
    let api_named = ("api/.hurl/settings.json", named);
    let api_inline = ("api/.hurl/settings.json", inline);
    let ws_named = (".hurl/settings.json", named);
    let ws_inline = (".hurl/settings.json", inline);
    let ws_vars = ("vars.env", "v=upper-file\n");
    let ws_env = (".hurl/.env", "v=upper-env\n");
    // What there is, the profile, and the value.
    type Case<'a> = (&'a [(&'a str, &'a str)], Option<&'a str>, &'a str);
    let cases: &[Case] = &[
        // A file that settings name wins over captures, with and without a `.env`.
        (&[cache, vars, api_named], None, "file"),
        (&[cache, vars, api_named, other], None, "file"),
        (&[cache, env], None, "cached"),
        (&[cache, vars, env, api_inline], None, "settings"),
        // The nearest level wins, whatever kind of source it is.
        (&[ws_named, ws_vars, env], None, "env"),
        (&[ws_named, ws_vars, cache], None, "cached"),
        (&[ws_named, ws_vars, ws_env], None, "upper-file"),
        (&[ws_inline, env], None, "env"),
        (&[ws_inline, cache], None, "cached"),
        (&[ws_inline, api_named, vars], None, "file"),
        (&[ws_inline, ws_env], None, "settings"),
        // The project's list of files replaces the workspace's.
        (
            &[
                ws_named,
                ws_vars,
                ws_env,
                api_named,
                ("api/vars.env", "x=1\n"),
            ],
            None,
            "upper-env",
        ),
        // A profile wins over all of them, wherever it is.
        (
            &[(".hurl/settings.json", profile), env, vars, api_named],
            Some("dev"),
            "profile",
        ),
    ];
    for (files, profile, expected) in cases {
        let (_dir, top) = repository(files);
        let root = top.join("api");
        write(&root, "t.hurl", &format!("GET {}/{{{{v}}}}\n", api.url));
        let mut args = vec!["run", "t.hurl"];
        args.extend(profile.iter().flat_map(|p| ["--profile", *p]));
        let (code, text) = cli(&root, &args);
        assert_eq!(code, 0, "{text}");
        debug(&root, "t.hurl", *profile);
        let path = format!("/{expected}");
        assert_eq!(api.take(), [path.as_str(), &path], "run, debug: {files:?}");
        assert_eq!(in_editor(&root, *profile), *expected, "editor: {files:?}");
    }
}

/// A value captured earlier in the run ranks as one from an earlier run.
#[test]
fn a_captured_value_ranks_the_same_in_one_run_and_in_two() {
    let api = Api::start();
    let login = format!("GET {}/login\n[Captures]\nv: jsonpath \"$.v\"\n", api.url)
        .replace("\n[Captures]", "\nHTTP 200\n[Captures]");
    let named = r#"{"variables": {"files": ["vars.env"]}}"#;
    let inline = r#"{"variables": {"inline": {"v": "settings"}}}"#;
    type Case<'a> = (&'a [(&'a str, &'a str)], &'a [&'a str], &'a str);
    let cases: &[Case] = &[
        (&[("api/.hurl/.env", "v=env\n")], &[], "captured"),
        (
            &[
                ("api/.hurl/settings.json", named),
                ("api/vars.env", "v=file\n"),
            ],
            &[],
            "file",
        ),
        (&[("api/.hurl/settings.json", inline)], &[], "settings"),
        (&[(".hurl/settings.json", inline)], &[], "captured"),
        (
            &[(".hurl/settings.json", named), ("vars.env", "v=upper\n")],
            &[],
            "captured",
        ),
        (
            &[(".hurl/settings.json", inline)],
            &["--variable", "v=given"],
            "given",
        ),
    ];
    for (files, options, expected) in cases {
        let (_dir, top) = repository(files);
        let root = top.join("api");
        write(&root, "a.hurl", &login);
        write(&root, "b.hurl", &format!("GET {}/{{{{v}}}}\n", api.url));
        for runs in [
            vec![vec!["a.hurl", "b.hurl"]],
            vec![vec!["a.hurl"], vec!["b.hurl"]],
        ] {
            let _ = std::fs::remove_file(root.join(".hurl/.env.cache"));
            for run in &runs {
                let args = [&["run"], run.as_slice(), options].concat();
                let (code, text) = cli(&root, &args);
                assert_eq!(code, 0, "{text}");
            }
            let got = api.take();
            assert_eq!(
                got,
                ["/login", &format!("/{expected}")],
                "{runs:?} {files:?}"
            );
        }
    }
}

#[test]
fn profiles_lists_the_workspaces_too_in_order() {
    let profile = |names: &[&str]| {
        let all = names
            .iter()
            .map(|n| (n.to_string(), json!({"variables": {"v": n, "a": 1}})));
        json!({"profiles": Value::Object(all.collect())}).to_string()
    };
    let (_dir, top) = repository(&[
        (".hurl/settings.json", &profile(&["staging", "prod"])),
        ("api/.hurl/settings.json", &profile(&["local", "dev"])),
    ]);
    let (code, text) = cli(&top.join("api"), &["profiles"]);
    assert_eq!(code, 0, "{text}");
    let names: Vec<&str> = text
        .lines()
        .filter_map(|l| l.strip_prefix("  ")?.split_once(" (variables: a, v)"))
        .map(|(name, _)| name)
        .collect();
    assert_eq!(names, ["dev", "local", "prod", "staging"], "{text}");
    write(&top, ".hurl/settings.json", "{ nope");
    let (code, text) = cli(&top.join("api"), &["profiles"]);
    assert!(code != 0 && text.contains("settings.json"), "{text}");
}

/// Files of several projects run with the options as given, however they are spelled, and
/// whatever the folders are called.
#[test]
fn a_run_over_several_projects_keeps_its_options() {
    let api = Api::start();
    let request = format!("GET {}/{{{{v}}}}\n", api.url);
    let (_dir, top) = repository(&[
        ("run/one/.hurl/.env", "v=1\n"),
        ("run/one/a.hurl", &request),
        ("run/two/.hurl/.env", "v=2\n"),
        ("run/two/b.hurl", &request),
    ]);
    let (code, text) = cli(&top, &["run", "run", "-oout.json", "-fjson"]);
    assert_eq!(code, 0, "{text}");
    assert_eq!(api.take(), ["/1", "/2"]);
    let out: Value =
        serde_json::from_str(&std::fs::read_to_string(top.join("out.json")).unwrap()).unwrap();
    assert_eq!(out["files"].as_array().unwrap().len(), 2, "{out}");
    for project in ["one", "two"] {
        let project = top.join("run").join(project);
        assert!(!project.join("out.json").exists(), "{project:?}");
    }
    // A value that starts with a dash, short options run together, and a lone `--`.
    let args = [
        "run",
        "--variable=v=-x",
        "-vfjunit",
        "-o",
        "out.xml",
        "--",
        "run",
    ];
    let (code, text) = cli(&top, &args);
    assert_eq!(code, 0, "{text}");
    assert_eq!(api.take(), ["/-x", "/-x"]);
    assert!(top.join("out.xml").is_file());
}
