//! Values that one file leaves for the files after it, in one run and through the cache in
//! `.hurl/`, end to end with the `hurl-tools` binary and a local API.

use std::io::{BufRead, BufReader, Write};
use std::net::TcpListener;
use std::path::Path;
use std::process::Command;

const BIN: &str = env!("CARGO_BIN_EXE_hurl-tools");

/// `/login` answers with a token (`tok-1`, `tok-2`, ...) and a user, anything else with the
/// request's target and `Authorization`: 401 without a token.
fn api() -> String {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    std::thread::spawn(move || {
        let mut logins = 0;
        for mut stream in listener.incoming().flatten() {
            let mut lines = BufReader::new(stream.try_clone().unwrap())
                .lines()
                .map_while(Result::ok)
                .take_while(|l| !l.is_empty());
            let first = lines.next().unwrap_or_default();
            let target = first.split_whitespace().nth(1).unwrap_or("/").to_string();
            let auth = lines
                .filter_map(|l| l.strip_prefix("Authorization: ").map(str::to_string))
                .last();
            let (code, out) = if target == "/login" {
                logins += 1;
                let token = format!("tok-{logins}");
                (
                    200,
                    serde_json::json!({"token": token, "user": {"id": 7}, "code": "007"}),
                )
            } else {
                let known = auth.as_ref().is_some_and(|a| a.starts_with("Bearer tok-"));
                let out = serde_json::json!({"target": target, "auth": auth, "id": 7});
                (if known { 200 } else { 401 }, out)
            };
            let out = out.to_string();
            let _ = write!(
                stream,
                "HTTP/1.1 {code} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{out}",
                out.len()
            );
        }
    });
    format!("http://{addr}")
}

struct Project(tempfile::TempDir);

impl Project {
    fn new(files: &[(&str, &str)]) -> Self {
        let p = Self(tempfile::tempdir().unwrap());
        p.write(".hurl/settings.json", "{}");
        for (name, text) in files {
            p.write(name, text);
        }
        p
    }

    fn write(&self, name: &str, text: &str) {
        let path = self.0.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }

    fn read(&self, name: &str) -> String {
        std::fs::read_to_string(self.0.path().join(name)).unwrap_or_default()
    }

    /// Exit code, then everything it printed.
    fn run(&self, args: &[&str]) -> (i32, String) {
        let out = Command::new(BIN)
            .arg("run")
            .args(args)
            .current_dir(self.0.path())
            .env("NO_PROXY", "127.0.0.1")
            .env("NO_COLOR", "1")
            .output()
            .unwrap();
        let text = [out.stdout, out.stderr].concat();
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&text).into_owned(),
        )
    }
}

fn login(api: &str) -> String {
    format!(
        "# @name login\nGET {api}/login\nHTTP 200\n[Captures]\ntoken: jsonpath \"$.token\"\nuid: jsonpath \"$.user.id\"\ncode: jsonpath \"$.code\"\n"
    )
}

fn users(api: &str) -> String {
    format!(
        "GET {api}/users/{{{{uid}}}}/{{{{code}}}}\nAuthorization: Bearer {{{{token}}}}\nHTTP 200\n[Asserts]\njsonpath \"$.target\" == \"/users/7/007\"\njsonpath \"$.id\" == {{{{uid}}}}\n"
    )
}

/// Everything saved under `.hurl/`, as text.
fn saved(dir: &Path) -> String {
    let mut out = String::new();
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let p = e.path();
        if p.is_dir() {
            out += &saved(&p);
        } else {
            out += &String::from_utf8_lossy(&std::fs::read(&p).unwrap_or_default());
        }
    }
    out
}

#[test]
fn captures_reach_the_next_file_and_the_next_run() {
    let api = api();
    let p = Project::new(&[("a.hurl", &login(&api)), ("b.hurl", &users(&api))]);
    // Files without scripts, also where they would run at the same time.
    for settings in ["{}", r#"{"run": {"parallel": true}}"#] {
        p.write(".hurl/settings.json", settings);
        let _ = std::fs::remove_file(p.0.path().join(".hurl/.env.cache"));
        let (code, text) = p.run(&["a.hurl", "b.hurl"]);
        assert_eq!(code, 0, "{text}");
        let (code, text) = p.run(&["b.hurl"]);
        assert_eq!(code, 0, "the next run: {text}");
    }
}

/// An agent's draft (`hurl_send`) runs from there.
#[test]
fn a_draft_leaves_the_projects_values_alone() {
    let api = api();
    let draft = ".hurl/cache/mcp/scratch.hurl";
    let p = Project::new(&[("a.hurl", &login(&api)), (draft, &login(&api))]);
    for file in ["a.hurl", draft] {
        let (code, text) = p.run(&[file]);
        assert_eq!(code, 0, "{text}");
    }
    let cache = p.read(".hurl/.env.cache");
    assert!(cache.contains("token=\"tok-1\""), "{cache}");
}

#[test]
fn a_file_run_too_early_names_the_one_to_run_first() {
    let api = api();
    let p = Project::new(&[("a.hurl", &login(&api)), ("b.hurl", &users(&api))]);
    let (code, text) = p.run(&["b.hurl", "a.hurl"]);
    assert_eq!(code, 3, "{text}");
    assert!(
        text.contains("captured in a.hurl: run a.hurl before b.hurl"),
        "{text}"
    );
}

#[test]
fn what_scripts_set_and_save_reaches_the_next_file_with_its_type() {
    let api = api();
    let check = r#"
        test("types", () => {
          expect(vars.get("ids")).toEqual([1, 2]);
          expect(vars.get("count")).toBe(3);
          expect(vars.get("text")).toBe("42");
        });"#;
    let p = Project::new(&[
        ("a.hurl", &format!("# @after set.js\nGET {api}/login\nHTTP 200\n")),
        ("b.hurl", &format!("# @before check.js\nGET {api}/{{{{saved}}}}\nAuthorization: Bearer {{{{token}}}}\nHTTP 200\n[Asserts]\njsonpath \"$.target\" == \"/kept\"\n")),
        (
            ".hurl/scripts/set.js",
            r#"vars.set("token", response.json().token); vars.set("ids", [1, 2]); vars.set("count", 3); vars.set("text", "42"); vars.persist("saved", "kept");"#,
        ),
        (".hurl/scripts/check.js", check),
    ]);
    let (code, text) = p.run(&["a.hurl", "b.hurl"]);
    assert_eq!(code, 0, "{text}");
    // The next run starts without what scripts set, unless asked to keep it.
    let (code, text) = p.run(&["b.hurl"]);
    assert_eq!(code, 3, "{text}");
    assert!(!p.read(".hurl/.env.cache").contains("count="), "{text}");
    p.run(&["--cache-captures", "a.hurl"]);
    let (code, text) = p.run(&["b.hurl"]);
    assert_eq!(code, 0, "the next run: {text}");
    // The env file is the one place of a persisted value: an edit there counts.
    assert!(
        !p.read(".hurl/.env.cache").contains("saved="),
        "{}",
        p.read(".hurl/.env.cache")
    );
}

#[test]
fn settings_the_profile_and_the_command_line_win_over_a_passed_value() {
    let api = api();
    let b = format!("GET {api}/{{{{uid}}}}\nAuthorization: Bearer tok-\nHTTP 200\n[Asserts]\njsonpath \"$.target\" == \"/{{{{want}}}}\"\n");
    let p = Project::new(&[("a.hurl", &login(&api)), ("b.hurl", &b)]);
    let (code, text) = p.run(&["--variable", "want=7", "a.hurl", "b.hurl"]);
    assert_eq!(code, 0, "{text}");
    p.write(".hurl/.env", "uid=from-env\n");
    let (code, text) = p.run(&["--variable", "want=7", "a.hurl", "b.hurl"]);
    assert_eq!(code, 0, "a captured value wins over .env: {text}");
    let args = [
        "--variable",
        "want=9",
        "--variable",
        "uid=9",
        "a.hurl",
        "b.hurl",
    ];
    let (code, text) = p.run(&args);
    assert_eq!(code, 0, "{text}");
    p.write(
        ".hurl/settings.json",
        r#"{"profiles": {"dev": {"variables": {"uid": "dev"}}}}"#,
    );
    let args = [
        "--profile",
        "dev",
        "--variable",
        "want=dev",
        "a.hurl",
        "b.hurl",
    ];
    let (code, text) = p.run(&args);
    assert_eq!(code, 0, "{text}");
}

#[test]
fn a_redacted_capture_is_passed_on_but_never_saved_or_shown() {
    let api = api();
    let a = login(&api).replace("\"$.token\"", "\"$.token\" redact");
    let look =
        r#"console.log("got", vars.get("token"), steps.from("a.hurl").login.captures.token);"#;
    let p = Project::new(&[
        ("a.hurl", &a),
        ("b.hurl", &users(&api)),
        ("c.hurl", &format!("# @before look.js\n{}", users(&api))),
        (".hurl/scripts/look.js", look),
    ]);
    for files in [&["a.hurl", "b.hurl"][..], &["a.hurl", "b.hurl", "c.hurl"]] {
        let (code, text) = p.run(files);
        assert_eq!(code, 0, "{text}");
        assert!(!text.contains("tok-"), "{text}");
        let saved = saved(&p.0.path().join(".hurl"));
        assert!(!saved.contains("tok-"), "{saved}");
    }
    let (code, text) = p.run(&["b.hurl"]);
    assert_eq!(code, 3, "{text}");
    assert!(text.contains("marked redact, so never saved"), "{text}");
}

#[test]
fn a_script_reads_the_requests_of_other_files() {
    let api = api();
    let look = r#"
        const login = steps.from("auth/a.hurl").login;
        test("login", () => {
          expect(login.response.status).toBe(200);
          expect(login.captures.uid).toBe(7);
          expect(login.response.json().user.id).toBe(7);
          expect(steps.from("auth/a.hurl")[1].name).toBe("login");
          expect(steps.from("never.hurl").x).toBe(undefined);
          expect(Object.keys(steps).includes("from")).toBe(false);
        });
        for (const file of ["gone.hurl", ".hurl/settings.json"]) {
          try { steps.from(file); } catch (e) { console.log(e.message); }
        }
        console.log("fromCache", login.fromCache);"#;
    let p = Project::new(&[
        ("auth/a.hurl", &login(&api)),
        ("never.hurl", &format!("# @name x\nGET {api}/x\n")),
        (
            "b.hurl",
            &format!("# @before look.js\nGET {api}/login\nHTTP 200\n"),
        ),
        (".hurl/scripts/look.js", look),
    ]);
    let (code, text) = p.run(&["auth/a.hurl", "b.hurl"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("fromCache false"), "{text}");
    assert!(text.contains("no file gone.hurl"), "{text}");
    assert!(text.contains("takes .hurl files only"), "{text}");
    let (code, text) = p.run(&["b.hurl"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("fromCache true"), "{text}");
}

/// One login for the whole run, by the script that needs it: nothing but `vars`.
#[test]
fn a_script_logs_in_once_for_all_files() {
    let api = api();
    let ensure = r#"
        if (!vars.get("token")) vars.set("token", hurl.run("_login.hurl").captures.token);
        console.log("using", vars.get("token"));"#;
    let get = format!("GET {api}/x\nAuthorization: Bearer {{{{token}}}}\nHTTP 200\n");
    let p = Project::new(&[
        (
            ".hurl/settings.json",
            r#"{"scripts": {"before": ["ensure.js"]}}"#,
        ),
        (".hurl/scripts/ensure.js", ensure),
        (
            "_login.hurl",
            &login(&api).replace("# @name", "# @before none.js\n# @name"),
        ),
        (".hurl/scripts/none.js", ""),
        ("a.hurl", &get),
        ("b.hurl", &get),
        ("c.hurl", &get),
    ]);
    // The login runs the project's script too, which would call it again.
    p.write(
        ".hurl/scripts/ensure.js",
        &format!("if (!run.file.startsWith(\"_\")) {{{ensure}}}"),
    );
    let (code, text) = p.run(&["a.hurl", "b.hurl", "c.hurl"]);
    assert_eq!(code, 0, "{text}");
    assert_eq!(text.matches("using tok-1").count(), 3, "{text}");
    // The next run doesn't start with a token that may have expired.
    let (code, text) = p.run(&["a.hurl", "b.hurl", "c.hurl"]);
    assert_eq!(code, 0, "{text}");
    assert_eq!(text.matches("using tok-2").count(), 3, "{text}");
}

#[test]
fn a_run_of_a_folder_or_project_starts_without_saved_values() {
    let api = api();
    let p = Project::new(&[
        ("login.hurl", &login(&api)),
        ("tests/users.hurl", &users(&api)),
    ]);
    // One after the other, named: the login serves the next run.
    assert_eq!(p.run(&["login.hurl"]).0, 0);
    let (code, text) = p.run(&["tests/users.hurl"]);
    assert_eq!(code, 0, "{text}");
    // The folder on its own doesn't work on a fresh clone, so it doesn't here either.
    let (code, text) = p.run(&["tests"]);
    assert_eq!(code, 3, "{text}");
    assert!(
        text.contains("have a value from an earlier run") && text.contains("--saved-values"),
        "{text}"
    );
    let users = Path::new("tests").join("users.hurl");
    assert!(
        text.contains(&format!(
            "captured in login.hurl: run login.hurl before {}, in the same run.",
            users.display()
        )),
        "{text}"
    );
    // The project passes, and leaves its values for what is sent next.
    std::fs::remove_file(p.0.path().join(".hurl/.env.cache")).unwrap();
    for _ in 0..2 {
        let (code, text) = p.run(&[]);
        assert_eq!(code, 0, "{text}");
    }
    let (code, text) = p.run(&["tests/users.hurl"]);
    assert_eq!(code, 0, "{text}");

    // Both ways to ask for the other behavior.
    assert_eq!(p.run(&["--saved-values", "tests"]).0, 0);
    assert_eq!(p.run(&["--fresh", "tests/users.hurl"]).0, 3);
    p.write(".hurl/settings.json", r#"{"run": {"savedValues": true}}"#);
    assert_eq!(p.run(&["tests"]).0, 0);
    assert_eq!(p.run(&["--fresh", "tests"]).0, 3);
}

/// A script that makes an id only when there is none reused it on the second run.
#[test]
fn a_whole_run_gives_scripts_no_results_or_values_of_earlier_ones() {
    let api = api();
    let look = r#"
        console.log("id", vars.has("uid"), "last", !!steps.login?.response, "other", !!steps.from("b.hurl").b?.response);"#;
    let p = Project::new(&[
        ("a.hurl", &format!("# @before look.js\n{}", login(&api))),
        ("b.hurl", &format!("# @name b\nGET {api}/login\nHTTP 200\n")),
        (".hurl/scripts/look.js", look),
    ]);
    for _ in 0..2 {
        let (code, text) = p.run(&[]);
        assert_eq!(code, 0, "{text}");
        assert!(text.contains("id false last false other false"), "{text}");
    }
    let (code, text) = p.run(&["a.hurl"]);
    assert_eq!(code, 0, "{text}");
    assert!(text.contains("id true last true other true"), "{text}");
}

#[test]
fn projects_of_one_run_start_fresh_too() {
    let api = api();
    let p = Project::new(&[
        ("one/.hurl/settings.json", "{}"),
        ("one/login.hurl", &login(&api)),
        ("one/sub/users.hurl", &users(&api)),
        ("two/.hurl/settings.json", "{}"),
        ("two/x.hurl", &format!("GET {api}/login\nHTTP 200\n")),
    ]);
    assert_eq!(p.run(&["one/login.hurl"]).0, 0);
    let (code, text) = p.run(&["one/sub", "two"]);
    assert_eq!(code, 3, "{text}");
    // Named files continue from what is saved, however many projects they are of.
    let (code, text) = p.run(&["one/sub/users.hurl", "two/x.hurl"]);
    assert_eq!(code, 0, "{text}");
}

/// The editors run each file of a folder in a process of its own.
#[test]
fn processes_of_one_run_pass_values_through_its_folder() {
    let api = api();
    let p = Project::new(&[("a.hurl", &login(&api)), ("b.hurl", &users(&api))]);
    let run = |shared: &Path, file: &str| {
        Command::new(BIN)
            .args(["run", "--json", "--cache-captures", file])
            .current_dir(p.0.path())
            .env("NO_PROXY", "127.0.0.1")
            .env("HURL_TOOLS_WHOLE_RUN", shared)
            .output()
            .unwrap()
            .status
            .code()
    };
    let (first, second) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    assert_eq!(run(first.path(), "b.hurl"), Some(3));
    assert_eq!(run(first.path(), "a.hurl"), Some(0));
    assert_eq!(run(first.path(), "b.hurl"), Some(0));
    assert_eq!(run(second.path(), "b.hurl"), Some(3), "another run");
    assert_eq!(p.run(&["b.hurl"]).0, 0, "a request sent after it");
}

/// The body goes to a file or a program as the server sent it, as with `hurl`.
#[test]
fn a_response_that_is_not_shown_on_a_terminal_is_not_reformatted() {
    let api = api();
    let p = Project::new(&[("a.hurl", &format!("GET {api}/login\nHTTP 200\n"))]);
    assert_eq!(p.run(&["a.hurl"]).1.trim_end().lines().count(), 1);
}

/// `/in` sets a session cookie, `/me` answers 401 without it.
#[test]
fn a_whole_run_starts_without_saved_cookies_and_saves_its_own() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let api = format!("http://{}", listener.local_addr().unwrap());
    std::thread::spawn(move || {
        for mut stream in listener.incoming().flatten() {
            let head: Vec<String> = BufReader::new(stream.try_clone().unwrap())
                .lines()
                .map_while(Result::ok)
                .take_while(|l| !l.is_empty())
                .collect();
            let known = head
                .iter()
                .any(|l| l.starts_with("Cookie:") && l.contains("sid=1"));
            let (code, set) = match (head[0].contains("/in"), known) {
                (true, _) => (200, "Set-Cookie: sid=1; Path=/\r\n"),
                (_, true) => (200, ""),
                _ => (401, ""),
            };
            let _ = write!(
                stream,
                "HTTP/1.1 {code} X\r\n{set}Content-Length: 0\r\nConnection: close\r\n\r\n"
            );
        }
    });
    let p = Project::new(&[
        ("in.hurl", &format!("GET {api}/in\nHTTP 200\n")),
        ("tests/me.hurl", &format!("GET {api}/me\nHTTP 200\n")),
    ]);
    let me = |args: &[&str]| p.run(args).0;
    assert_eq!(me(&["in.hurl"]), 0);
    assert_eq!(me(&["tests/me.hurl"]), 0);
    assert_eq!(me(&["tests"]), 4, "a fresh run has no session");
    assert_eq!(me(&["tests/me.hurl"]), 0, "and leaves the saved one alone");
    assert_eq!(me(&[]), 0, "in.hurl runs first");
}
