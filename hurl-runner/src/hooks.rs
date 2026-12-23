//! Runs `.hurl` files whose requests have JavaScript hooks.
//!
//! Hooks are bound with comments right above a request:
//!
//! ```hurl
//! # @before auth.js
//! # @after checks/users.js
//! GET {{host}}/users
//! ```
//!
//! or for every request in `.hurl/settings.json` (`"scripts": {"before": ["auth.js"]}`).
//! A file with hooks runs one request at a time through the embedded Hurl CLI, so a
//! `before` hook can set variables the request uses, and an `after` hook sees its response.
//! Captures, hook variables and cookies carry from one request to the next, and the
//! per-request reports are merged so the rest of hurl-runner sees one result per file.

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::passing::Passed;
use anyhow::{Context, Result};
pub use hurl_embedded::inspect::{Edit, Event};
pub use hurl_script::JarCookie;
use hurl_script::{
    Header, HookInput, ParamEdit, Phase, ProjectInfo, RequestEdits, RequestInfo, ResponseInfo,
    RunInfo, ScriptHost, StepInfo,
};

use crate::runlog::{self, By, Effect, Step};
use crate::{cookie_jar, request_edit, trace};
use serde::Deserialize;
use serde_json::Value;

/// Hooks for every request, from `.hurl/settings.json`.
#[derive(Debug, Default, Clone, Deserialize)]
pub struct ScriptsConfig {
    #[serde(default)]
    pub before: Vec<String>,
    #[serde(default)]
    pub after: Vec<String>,
    /// Per-hook time limit in milliseconds.
    #[serde(default, rename = "timeoutMs", alias = "timeout_ms")]
    pub timeout_ms: Option<u64>,
    /// `onError` handlers for every request.
    #[serde(default, rename = "onError", alias = "on_error")]
    pub on_error: Vec<String>,
    /// How many times an `onError` handler may retry one request (default 2).
    #[serde(default, rename = "maxRetries", alias = "max_retries")]
    pub max_retries: Option<u32>,
    /// How deep `hurl.run()` calls may nest (default 16).
    #[serde(default, rename = "maxDepth", alias = "max_depth")]
    pub max_depth: Option<u32>,
}

/// A hook bound to a request, and the line its binding is on (for reporting failures).
#[derive(Debug, Clone, PartialEq)]
pub struct Binding {
    pub script: String,
    pub line: u32,
}

/// A request in a `.hurl` file and its hooks.
#[derive(Debug, Clone, PartialEq)]
pub struct EntryHooks {
    pub index: u32,
    pub line: u32,
    pub method: String,
    pub url: String,
    /// From a `# @name <name>` comment above the request; hooks reach it as `steps[name]`.
    pub name: Option<String>,
    pub before: Vec<Binding>,
    pub after: Vec<Binding>,
    /// `# @onError` handlers, then those from settings.
    pub on_error: Vec<Binding>,
}

/// Hurl's parse error for `content`, as Hurl prints it (`line:column`, the source line and
/// what was expected), or `None` if the file parses.
pub fn parse_error(content: &str) -> Option<String> {
    use hurl_core::error::DisplaySourceError;
    let e = hurl_core::parser::parse_hurl_file(content).err()?;
    let lines: Vec<&str> = content.lines().collect();
    Some(format!(
        "{} at line {}, column {}\n{}",
        e.description(),
        e.pos.line,
        e.pos.column,
        e.message(&lines).to_string(hurl_core::text::Format::Plain)
    ))
}

/// Finds each request in `content` and the `# @before` / `# @after` comments right above it,
/// then adds the hooks from settings. Returns `None` if the file does not parse.
pub fn entry_hooks(content: &str, settings: &ScriptsConfig) -> Option<Vec<EntryHooks>> {
    let file = hurl_core::parser::parse_hurl_file(content).ok()?;
    let lines: Vec<&str> = content.lines().collect();
    let mut out = Vec::new();
    for (i, entry) in file.entries.iter().enumerate() {
        let line = entry.request.url.source_info.start.line as u32;
        let text = lines.get(line as usize - 1).copied().unwrap_or("").trim();
        let mut parts = text.split_whitespace();
        let method = parts.next().unwrap_or("").to_string();
        let url = parts.next().unwrap_or("").to_string();

        let mut before: Vec<Binding> = settings
            .before
            .iter()
            .map(|s| Binding {
                script: s.clone(),
                line,
            })
            .collect();
        let mut after: Vec<Binding> = settings
            .after
            .iter()
            .map(|s| Binding {
                script: s.clone(),
                line,
            })
            .collect();
        // Walk up through the comment block directly above the request.
        let mut own_before = Vec::new();
        let mut own_after = Vec::new();
        let mut own_error = Vec::new();
        let mut name = None;
        let mut l = line as usize - 1;
        while l > 0 {
            let above = lines[l - 1].trim();
            if !above.starts_with('#') {
                break;
            }
            let directive = above.trim_start_matches('#').trim();
            if let Some(script) = directive.strip_prefix("@before") {
                own_before.push(Binding {
                    script: script.trim().to_string(),
                    line: l as u32,
                });
            } else if let Some(script) = directive.strip_prefix("@after") {
                own_after.push(Binding {
                    script: script.trim().to_string(),
                    line: l as u32,
                });
            } else if let Some(script) = directive.strip_prefix("@onError") {
                own_error.push(Binding {
                    script: script.trim().to_string(),
                    line: l as u32,
                });
            } else if let Some(n) = directive.strip_prefix("@name ") {
                name = Some(n.trim().to_string()).filter(|n| !n.is_empty());
            }
            l -= 1;
        }
        own_before.reverse();
        own_after.reverse();
        own_error.reverse();
        let mut on_error: Vec<Binding> = own_error
            .into_iter()
            .filter(|b| !b.script.is_empty())
            .collect();
        on_error.extend(settings.on_error.iter().map(|s| Binding {
            script: s.clone(),
            line,
        }));
        before.extend(own_before.into_iter().filter(|b| !b.script.is_empty()));
        after.extend(own_after.into_iter().filter(|b| !b.script.is_empty()));
        out.push(EntryHooks {
            index: i as u32 + 1,
            line,
            method,
            url,
            name,
            before,
            after,
            on_error,
        });
    }
    Some(out)
}

/// The first and last line (1-based) of what each request checks in its response: from its
/// `HTTP` line to its last capture or assert.
pub fn response_lines(content: &str) -> Vec<Option<(u32, u32)>> {
    use hurl_core::ast::SectionValue;
    let Ok(file) = hurl_core::parser::parse_hurl_file(content) else {
        return Vec::new();
    };
    file.entries
        .iter()
        .map(|entry| {
            let r = entry.response.as_ref()?;
            let first = r.version.source_info.start.line;
            let headers = r.headers.iter().map(|h| h.value.source_info.end.line);
            let sections = r.sections.iter().flat_map(|s| match &s.value {
                SectionValue::Captures(c) => c
                    .iter()
                    .map(|c| c.name.source_info.start.line)
                    .collect::<Vec<_>>(),
                SectionValue::Asserts(a) => a
                    .iter()
                    .map(|a| a.predicate.predicate_func.source_info.end.line)
                    .collect(),
                _ => Vec::new(),
            });
            let body = r.body.as_ref().map(|b| b.space0.source_info.start.line);
            let last = headers.chain(sections).chain(body).max().unwrap_or(first);
            Some((first as u32, last.max(first) as u32))
        })
        .collect()
}

/// True if any request in the file has a hook.
pub fn has_hooks(entries: &[EntryHooks]) -> bool {
    entries
        .iter()
        .any(|e| !e.before.is_empty() || !e.after.is_empty() || !e.on_error.is_empty())
}

/// What a scripted run needs from the runner.
#[derive(Debug, Clone)]
pub struct ScriptedRun {
    /// Hurl arguments for the file without input files, `--from-entry`, `--to-entry` or report options.
    pub base_args: Vec<String>,
    pub report_dir: PathBuf,
    pub host: ScriptHost,
    /// Variables a hook sees at the start (env files and settings).
    pub vars: BTreeMap<String, Value>,
    /// Where each of `vars` comes from, such as `.hurl/.env` or `profile dev`.
    pub sources: BTreeMap<String, String>,
    pub secrets: BTreeMap<String, String>,
    pub profile: Option<String>,
    pub from_entry: Option<u32>,
    pub to_entry: Option<u32>,
    /// Suppress response output (the caller wants structured results only).
    pub quiet: bool,
    /// Run Hurl in a child process with stdout discarded, for callers whose stdout carries
    /// a protocol (the debug adapter). Hurl's error output is then returned in
    /// [`EntryOutcome::stderr`] for the caller to show.
    pub isolated: bool,
    /// Hook settings: global hooks, retries and the `hurl.run()` depth limit.
    pub scripts: ScriptsConfig,
    /// The run-time path of the `hurl.run()` call that started this run ("" at the top).
    pub call_path: String,
    /// How many `hurl.run()` calls deep this run is.
    pub depth: u32,
    /// Auth for each request (settings `auth`): a request's own credentials or
    /// `# @auth none` win.
    pub auth: Option<crate::auth::Applied>,
    /// What the files of the run pass on to each other.
    pub passed: Passed,
}

/// A hook `test()`: where it is bound, its message, and whether it passed.
#[derive(Debug, Clone, PartialEq)]
pub struct HookCheck {
    pub line: u32,
    pub script: String,
    pub name: String,
    pub passed: bool,
    pub message: String,
}

/// The outcome of one request run by an [`EntryRunner`].
#[derive(Debug, Clone)]
pub struct EntryOutcome {
    /// Hurl's exit code for the request, combined with hook results (4: a hook test failed,
    /// 3: a before hook threw and the request did not run).
    pub exit_code: i32,
    /// The request's entry in Hurl's JSON report, with hook failures added as asserts.
    pub report_entry: Option<Value>,
    pub response: Option<ResponseInfo>,
    /// Captures of this request.
    pub captures: Vec<(String, Value)>,
    /// Hook failures: (line of the binding, message).
    pub failures: Vec<(u32, String)>,
    /// Every hook test, passed or not.
    pub checks: Vec<HookCheck>,
    /// Console output of the hooks: (script, level, message), secrets redacted.
    pub logs: Vec<(String, String, String)>,
    /// One record per hook call, as cached under `hooks` (see [`hook_record`]).
    pub hooks: Vec<Value>,
    /// Why the request was not sent, when a before hook called `ctx.skip()` or an
    /// `onError` handler chose `skip`.
    pub skipped: Option<String>,
    /// Why the file stops here, when a hook called `hurl.stop()` or a handler chose `abort`.
    pub stop: Option<String>,
    /// How many times `onError` handlers had the request run again.
    pub retries: u32,
    /// What Hurl wrote to standard error for this request, when it was held back because
    /// the request has `onError` handlers: errors of attempts a handler retried come first,
    /// marked as retries. Empty when Hurl's output went straight through.
    pub stderr: String,
}

impl EntryOutcome {
    /// Hurl stops a file at a runtime error; later requests should not run.
    /// Whether the file stops after this request: `hurl.stop()` or `abort()`, or a failure
    /// (a failed assert or test, a hook that threw, no response), as Hurl stops a file at
    /// its first failure. With `continue_on_error` (Hurl's `--continue-on-error`,
    /// `"continueOnError"` in settings) only Hurl's own errors, such as a refused
    /// connection, stop it; failed asserts and hooks that threw don't.
    pub fn stops_file(&self, continue_on_error: bool) -> bool {
        if self.stop.is_some() {
            return true;
        }
        if self.exit_code == 0 || self.skipped.is_some() {
            return false;
        }
        if !continue_on_error {
            return true;
        }
        let hook_threw = self
            .hooks
            .iter()
            .any(|h| h.get("error").is_some() && h["phase"] != "onError");
        self.exit_code != 4 && !hook_threw
    }
}

/// A step inside a request, for a debugger that follows it (see [`EntryRunner::follow`]).
#[derive(Debug, Clone)]
pub enum Stage {
    /// A hook is about to run.
    Hook {
        phase: Phase,
        script: String,
        line: u32,
    },
    /// A hook ran and set these variables.
    HookDone {
        script: String,
        set: Vec<(String, Value)>,
        /// `set` with secrets redacted, for display.
        shown: Vec<(String, Value)>,
        /// What the request's hooks logged so far: script, level and message.
        logs: Vec<(String, String, String)>,
    },
    /// An `onError` handler has the request run again.
    Retry { script: String, attempt: u32 },
    /// The engine's own steps, with lines of the real file.
    Engine(Event),
}

/// What the debugger changed while a request was paused at a [`Stage`].
#[derive(Debug, Clone, Default)]
pub struct StageReply {
    /// Changes to the request, at [`Event::Request`].
    pub edits: Vec<Edit>,
    /// Variables that were set.
    pub vars: BTreeMap<String, Value>,
    /// Secrets that were captured, by name.
    pub secrets: BTreeMap<String, String>,
    /// The cookie jar before and after requests that ran meanwhile.
    pub cookies: Option<(Vec<JarCookie>, Vec<JarCookie>)>,
}

/// Called at each [`Stage`]; the request goes on when it returns, and is given up when it
/// fails.
pub type Follow = Box<dyn FnMut(Stage) -> Result<StageReply> + Send>;

/// What it takes to run a request typed in the debugger with the state of a paused run.
#[derive(Debug, Clone)]
pub struct Scratch {
    run: ScriptedRun,
    file: PathBuf,
    jar: PathBuf,
    pub vars: BTreeMap<String, Value>,
    pub dynamic: BTreeMap<String, Value>,
}

/// What a [`Scratch`] run did.
#[derive(Debug, Clone)]
pub struct ScratchOutcome {
    pub outcomes: Vec<EntryOutcome>,
    /// The engine's events of all its requests.
    pub events: Vec<Event>,
    /// Variables that captures and hooks set.
    pub set: BTreeMap<String, Value>,
    /// The secrets it captured, by name. Those in `set` too have their real value there.
    pub secrets: BTreeMap<String, String>,
    /// The cookie jar before and after.
    pub cookies: (Vec<JarCookie>, Vec<JarCookie>),
}

/// What a JavaScript expression gave.
#[derive(Debug, Clone)]
pub struct JsOutcome {
    /// `None` for `undefined`.
    pub value: Option<Value>,
    pub logs: Vec<String>,
    /// Variables it set.
    pub set: BTreeMap<String, Value>,
    /// Its changes to the cookie jar.
    pub cookies: Vec<hurl_script::CookieEdit>,
}

impl Scratch {
    /// The cookies the session has now, with what set each one when that is known.
    pub fn cookies(&self) -> Vec<(JarCookie, Option<By>)> {
        cookie_jar::read(&self.jar)
            .into_iter()
            .map(|c| {
                let by = runlog::cookie_by(&c.domain, &c.name);
                (c, by)
            })
            .collect()
    }

    /// Changes the session's cookies by hand; returns the jar before and after.
    pub fn change_cookies(
        &self,
        edits: &[hurl_script::CookieEdit],
    ) -> Result<(Vec<JarCookie>, Vec<JarCookie>)> {
        let mut jars = (Vec::new(), Vec::new());
        cookie_jar::edit(&self.jar, |cookies| {
            jars.0 = cookies.clone();
            cookie_jar::apply(cookies, edits);
            jars.1 = cookies.clone();
        })
        .context("changing the cookies")?;
        for e in edits {
            if let hurl_script::CookieEdit::Set { cookie } = e {
                runlog::cookie_set(&cookie.domain, &cookie.name, By::hand());
            }
        }
        Ok(jars)
    }

    /// Secrets of the session, by name.
    pub fn secrets(&self) -> &BTreeMap<String, String> {
        &self.run.secrets
    }

    /// Adds a secret that was captured meanwhile.
    pub fn add_secret(&mut self, name: &str, value: &str) {
        self.run.secrets.insert(name.to_string(), value.to_string());
    }

    /// Hooks run without waiting for a JavaScript debugger.
    pub fn without_debugging(&mut self) {
        self.run.host = self.run.host.clone().without_debugging();
    }

    /// Evaluates a JavaScript expression, or runs statements, with what a hook has in scope (`vars`, `response`,
    /// `steps`, ...).
    pub fn eval_js(&self, expression: &str, response: Option<ResponseInfo>) -> Result<JsOutcome> {
        const RESULT: &str = "hurl-console-result:";
        let dir = self.run.report_dir.join("console-js");
        fs::create_dir_all(&dir)?;
        let source = expression.trim().trim_end_matches(';');
        let as_expression = Value::String(format!("(async () => ({source}\n))"));
        let as_statements = Value::String(format!("(async () => {{ {source}\n}})"));
        // `eval` only parses here, so what doesn't parse as an expression hasn't run yet.
        fs::write(
            dir.join("console.js"),
            format!(
                "let __run; try {{ __run = eval({as_expression}); }} catch {{ __run = eval({as_statements}); }}\nconst __value = await __run();\nconsole.log('{RESULT}' + (__value === undefined ? '' : JSON.stringify(__value)));\n"
            ),
        )?;
        let mut run = self.run.clone();
        let mut dirs = vec![run.host.scripts_dir().to_path_buf()];
        dirs.extend(crate::levels::inherited_script_dirs(&project_root(
            &self.file,
        )));
        run.host = ScriptHost::new(dir).with_inherited_dirs(dirs);
        run.vars = self.vars.clone();
        run.base_args
            .extend(["--cookie-jar".into(), self.jar.display().to_string()]);
        let mut runner = EntryRunner::new(run, &self.file, Vec::new());
        let binding = Binding {
            script: "console.js".into(),
            line: 0,
        };
        let phase = if response.is_some() {
            Phase::After
        } else {
            Phase::Before
        };
        let mut logs = Vec::new();
        let request = RequestInfo::default();
        let out = runner.call(&binding, phase, &request, response, &[], &mut logs)?;
        let mut value = None;
        let mut shown = Vec::new();
        for (_, _, line) in logs {
            match line.strip_prefix(RESULT) {
                Some(json) => value = serde_json::from_str(json).ok(),
                None => shown.push(line),
            }
        }
        Ok(JsOutcome {
            value,
            logs: shown,
            set: out.vars,
            cookies: out.cookies,
        })
    }

    /// Runs `text` (one or more requests) with the session's variables, cookies, auth and
    /// options. Stops at the first request that fails.
    pub fn run(&self, text: &str) -> Result<ScratchOutcome> {
        // Nothing is bound to it but its own comments: hooks from settings do apply.
        let entries = entry_hooks(text, &self.run.scripts).with_context(|| {
            format!(
                "not a Hurl request: {}",
                parse_error(text).unwrap_or_default()
            )
        })?;
        let n = NESTED_RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut run = self.run.clone();
        run.report_dir = run.report_dir.join(format!("console-{n}"));
        fs::create_dir_all(&run.report_dir)?;
        let before = cookie_jar::read(&self.jar);
        run.base_args
            .extend(["--cookie-jar".into(), self.jar.display().to_string()]);
        if !run.base_args.iter().any(|a| a == "--file-root") {
            let dir = self.file.parent().filter(|d| !d.as_os_str().is_empty());
            let dir = dir.unwrap_or(Path::new("."));
            run.base_args
                .extend(["--file-root".into(), dir.display().to_string()]);
        }
        run.vars = self.vars.clone();
        run.quiet = true;
        let file = run.report_dir.join("console.hurl");
        fs::write(&file, text)?;
        let mut runner = EntryRunner::new(run, &file, entries.clone());
        runner.set_project_root(&project_root(&self.file));
        runner.dynamic = self.dynamic.clone();
        let events = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = events.clone();
        runner.follow(Some(Box::new(move |stage| {
            if let (Stage::Engine(e), Ok(mut seen)) = (stage, seen.lock()) {
                seen.push(e);
            }
            Ok(StageReply::default())
        })));
        let mut outcomes = Vec::new();
        for e in &entries {
            let outcome = runner.run_entry(e.index, false)?;
            let stop = outcome.stops_file(false);
            outcomes.push(outcome);
            if stop {
                break;
            }
        }
        let set = runner
            .dynamic
            .iter()
            .filter(|(k, v)| self.dynamic.get(*k) != Some(v))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let secrets = runner
            .run
            .secrets
            .iter()
            .filter(|(k, v)| self.run.secrets.get(*k) != Some(v))
            .map(|(k, v)| (k.clone(), v.clone()))
            .collect();
        let after = cookie_jar::read(&self.jar);
        runner.follow(None);
        let events = events.lock().map(|e| e.clone()).unwrap_or_default();
        Ok(ScratchOutcome {
            outcomes,
            events,
            set,
            secrets,
            cookies: (before, after),
        })
    }
}

/// Identifies this process's run in `ctx.run.id`.
static RUN: once_cell::sync::Lazy<(String, String)> = once_cell::sync::Lazy::new(|| {
    let now = chrono::Utc::now();
    (
        format!("{}-{}", now.format("%Y%m%dT%H%M%S%3fZ"), std::process::id()),
        now.to_rfc3339(),
    )
});

/// Environment variable naming a file where hooks' `secrets.set()` calls are written, one
/// JSON object per line, for the editor to move into its keychain.
pub const SECRETS_OUT_ENV: &str = "HURL_TOOLS_SECRETS_OUT";

/// Runs the requests of one file one at a time, with hooks, carrying captures, hook
/// variables and cookies from one request to the next. hurl-runner uses it for files with
/// hooks, and the debug adapter uses it to step through any file.
pub struct EntryRunner {
    run: ScriptedRun,
    file: PathBuf,
    content: String,
    entries: Vec<EntryHooks>,
    report: PathBuf,
    jar: PathBuf,
    /// Results of the requests that are done. The report on disk only ever holds the
    /// request that runs now: reading and writing a growing one for each request would
    /// make every request of a long run slower than the one before it.
    done: Vec<Value>,
    /// How many of `done` are other files' results, from before this run.
    start: usize,
    /// Tells this run's files in the report folder from those of other files.
    id: usize,
    vars: BTreeMap<String, Value>,
    dynamic: BTreeMap<String, Value>,
    /// Latest data of each request of the file, for `steps` in hooks.
    steps: BTreeMap<u32, StepInfo>,
    project: ProjectInfo,
    workspace: Option<ProjectInfo>,
    run_info: RunInfo,
    has_file_root: bool,
    /// What each request says about auth (own credentials, `# @auth none`), by index - 1.
    auth_requests: Vec<crate::auth::RequestAuth>,
    /// Follows each request step by step, for the debugger.
    follower: Option<Follow>,
    /// Names defined by `--secrets-file`, which Hurl reads itself.
    secrets_file_names: Vec<String>,
    /// The `hurl.run()` call that started this run.
    caller: Option<Caller>,
    /// What set each variable that changed since the run started.
    origins: BTreeMap<String, By>,
    /// The run log's step for the request that runs now, and those before it when Hurl
    /// itself sent the request more than once (`retry` or `repeat` in `[Options]`).
    step: Option<Step>,
    earlier_steps: Vec<Step>,
    /// The bodies the last request sent.
    sent_bodies: Vec<hurl_embedded::SentBodies>,
}

/// The `hurl.run()` call a file runs for, as the run log shows it.
#[derive(Debug, Clone)]
struct Caller {
    /// The file the whole run was asked for.
    root: String,
    /// The step whose hook called.
    step: u32,
    by: By,
    phase: Phase,
    key: Option<String>,
}

/// What hooks see as `workspace`: the levels above project `root`, with the variables
/// the project inherits from them (each level's env files, then its inline settings; the
/// nearest level winning). `None` when `root` is the only level.
fn workspace_info(root: &Path) -> Option<ProjectInfo> {
    let lv = crate::levels::levels(root);
    let upper = &lv[..lv.len().checked_sub(1)?];
    let top = upper.first()?;
    let hurl_env = std::env::var("HURL_ENV").ok();
    let shown = |p: &Path| p.display().to_string().replace('\\', "/");
    let mut variables = BTreeMap::new();
    let mut sources = BTreeMap::new();
    let mut levels = Vec::new();
    for level in upper {
        let mut own = BTreeMap::new();
        for f in level.env_files(hurl_env.as_deref()) {
            let label = crate::levels::shown_from(&f, root);
            for (k, v) in read_dotenv_files(std::slice::from_ref(&f)) {
                sources.insert(k.clone(), label.clone());
                own.insert(k, v);
            }
        }
        if let Some(inline) = level.settings()["variables"]["inline"].as_object() {
            let label = crate::levels::shown_from(&level.settings_path(), root);
            for (k, v) in inline {
                sources.insert(k.clone(), label.clone());
                own.insert(k.clone(), v.clone());
            }
        }
        variables.extend(own.clone());
        levels.push(serde_json::json!({"root": shown(&level.dir), "variables": own}));
    }
    Some(ProjectInfo {
        root: shown(&top.dir),
        scope: ".".into(),
        profile: None,
        variables,
        sources,
        levels,
    })
}

/// Takes `--cookie`, `--cookie-jar` and `--secret` out of `args`: the runner passes its
/// own jar and secrets with every request. Returns the jar named by `--cookie-jar`.
///
/// `--parallel` and `--jobs` go too: each call runs one request, and Hurl's parallel
/// workers read the file themselves, so they would send it without the hooks' changes
/// (see [`hurl_embedded::run_cli_with_text_from`]).
fn split_args(args: Vec<String>) -> (Vec<String>, Option<PathBuf>) {
    let mut out = Vec::with_capacity(args.len());
    let mut jar = None;
    let mut it = args.into_iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--cookie" | "-b" | "--secret" | "--jobs" => {
                it.next();
            }
            "--parallel" => {}
            "--cookie-jar" | "-c" => jar = it.next().map(PathBuf::from),
            _ => out.push(a),
        }
    }
    (out, jar)
}

/// The folder with `.hurl/` that `file` belongs to: the nearest one above it, else the
/// working directory.
fn project_root(file: &Path) -> PathBuf {
    let cwd = std::env::current_dir().unwrap_or_default();
    let abs = if file.is_absolute() {
        file.to_path_buf()
    } else {
        cwd.join(file)
    };
    abs.ancestors()
        .skip(1)
        .find(|d| crate::is_project_dir(d))
        .map(Path::to_path_buf)
        .unwrap_or(cwd)
}

/// Runs started by this process, for `EntryRunner::id`.
static RUNNERS: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

impl EntryRunner {
    pub fn new(mut run: ScriptedRun, file: &Path, entries: Vec<EntryHooks>) -> Self {
        let report = run.report_dir.join("report.json");
        let done = read_report(&report);
        let _ = fs::remove_file(&report);
        let start = done.len();
        let id = RUNNERS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let steps = cached_steps(file, &entries, run.profile.as_deref());
        let (base_args, jar) = split_args(std::mem::take(&mut run.base_args));
        run.base_args = base_args;
        let has_file_root = run.base_args.iter().any(|a| a == "--file-root");
        let secrets_file_names = run
            .base_args
            .windows(2)
            .filter(|a| a[0] == "--secrets-file")
            .flat_map(|a| read_dotenv_files(&[PathBuf::from(&a[1])]).into_keys())
            .collect();
        let root = project_root(file);
        let shown = |p: &Path| p.display().to_string().replace('\\', "/");
        let abs_file = if file.is_absolute() {
            file.to_path_buf()
        } else {
            std::env::current_dir().unwrap_or_default().join(file)
        };
        let workspace = workspace_info(&root);
        let scope = workspace
            .as_ref()
            .and_then(|w| root.strip_prefix(&w.root).ok().map(shown))
            .unwrap_or_else(|| ".".to_string());
        let project = ProjectInfo {
            root: shown(&root),
            scope,
            profile: run.profile.clone(),
            variables: run.vars.clone(),
            sources: run.sources.clone(),
            levels: Vec::new(),
        };
        let run_info = RunInfo {
            id: RUN.0.clone(),
            file: shown(abs_file.strip_prefix(&root).unwrap_or(file)),
            started_at: RUN.1.clone(),
            os: std::env::consts::OS.to_string(),
            arch: std::env::consts::ARCH.to_string(),
            ci: std::env::var_os("CI").is_some_and(|v| !v.is_empty() && v != "false"),
            hurl_version: hurl_embedded::HURL_VERSION.trim().to_string(),
            tools_version: env!("CARGO_PKG_VERSION").to_string(),
        };
        // Secrets of files before this one are captures, which this file may replace.
        let dynamic = run
            .passed
            .secret_names()
            .into_iter()
            .filter_map(|name| {
                let value = run.secrets.get(&name)?.clone();
                Some((name, Value::String(value)))
            })
            .collect();
        let content = crate::partial::read(file).unwrap_or_default();
        let auth_requests = if run.auth.is_some() {
            crate::auth::requests(&content)
        } else {
            Vec::new()
        };
        Self {
            file: file.to_path_buf(),
            content,
            auth_requests,
            steps,
            entries,
            jar: jar.unwrap_or_else(|| run.report_dir.join(format!("cookies-{id}.txt"))),
            report,
            done,
            start,
            id,
            vars: run.vars.clone(),
            dynamic,
            run,
            project,
            workspace,
            run_info,
            has_file_root,
            follower: None,
            secrets_file_names,
            caller: None,
            origins: BTreeMap::new(),
            step: None,
            earlier_steps: Vec::new(),
            sent_bodies: Vec::new(),
        }
    }

    /// Has `follow` called at each step inside the requests that run from now on. The
    /// engine's own steps are followed only in an `isolated` run.
    pub fn follow(&mut self, follow: Option<Follow>) {
        self.follower = follow;
    }

    /// A copy of this run's state, to run other requests with while one is paused.
    pub fn scratch(&self) -> Scratch {
        Scratch {
            run: self.run.clone(),
            file: self.file.clone(),
            jar: self.jar.clone(),
            vars: self.vars.clone(),
            dynamic: self.dynamic.clone(),
        }
    }

    /// Takes in a change of the file: `entries` are its requests now.
    pub fn reload(&mut self, content: &str, entries: Vec<EntryHooks>) {
        self.content = content.to_string();
        if self.run.auth.is_some() {
            self.auth_requests = crate::auth::requests(content);
        }
        self.entries = entries;
    }

    /// Sets a variable for the requests that follow.
    pub fn set_variable(&mut self, name: &str, value: Value) {
        // Over a capture marked `redact` it is a plain variable from here on, as in Hurl.
        // (Hurl reads `HURL_SECRET_<name>` itself, and that one wins.)
        let captured = self.run.secrets.get(name).is_some_and(|s| {
            self.dynamic.get(name).and_then(Value::as_str) == Some(s)
                && std::env::var_os(format!("HURL_SECRET_{name}")).is_none()
        });
        if captured {
            if let Some(old) = self.run.secrets.remove(name) {
                self.keep_redacted(&old);
            }
        }
        self.vars.insert(name.to_string(), value.clone());
        self.dynamic.insert(name.to_string(), value);
    }

    /// Sets a variable whose value is redacted everywhere, as a capture marked `redact`.
    pub fn set_secret(&mut self, name: &str, value: &str) {
        self.set_variable(name, Value::String(value.to_string()));
        // Hurl replaces an empty secret between all characters of its output, and refuses
        // a second secret with a name of its secrets file.
        if value.is_empty() || self.secrets_file_names.iter().any(|n| n == name) {
            self.keep_redacted(value);
            return;
        }
        let old = self.run.secrets.insert(name.to_string(), value.to_string());
        if let Some(old) = old {
            self.keep_redacted(&old);
        }
    }

    /// Has `value` redacted from now on, though no variable stands for it (any more).
    fn keep_redacted(&mut self, value: &str) {
        let secrets = &mut self.run.secrets;
        if value.is_empty() || secrets.values().any(|v| v == value) {
            return;
        }
        let name = (1..)
            .map(|n| format!("{}{n}", hurl_script::FORMER_SECRET))
            .find(|n| !secrets.contains_key(n));
        secrets.extend(name.map(|n| (n, value.to_string())));
    }

    /// Takes in what Hurl captured, with the real values: its report has them redacted.
    fn take_captured(&mut self, captured: hurl_embedded::Captured) -> Result<Vec<(String, Value)>> {
        note_captured(&captured);
        self.sent_bodies = captured.sent;
        if let Some(cookies) = &captured.cookies {
            fs::write(
                &self.jar,
                cookie_jar::serialize(&cookie_jar::parse(cookies)),
            )
            .context("writing the cookie jar")?;
        }
        for (name, value) in &captured.captures {
            match value {
                Value::String(s) if captured.redacted.contains(name) => self.set_secret(name, s),
                _ => self.set_variable(name, value.clone()),
            }
        }
        for secret in &captured.secrets {
            self.keep_redacted(secret);
        }
        Ok(captured.captures)
    }

    /// Redacts the cookie jar when the file is done, as Hurl does. Until then it holds the
    /// real values, which the next request sends.
    fn redact_jar(&self) {
        // A file that `hurl.run()` runs shares the jar of its caller, which goes on.
        if self.run.depth > 0 {
            return;
        }
        let mut cookies = cookie_jar::read(&self.jar);
        let before = cookies.clone();
        for c in &mut cookies {
            c.value = redact_secrets(&c.value, &self.run.secrets);
        }
        if cookies != before {
            let _ = fs::write(&self.jar, cookie_jar::serialize(&cookies));
        }
    }

    /// The project hooks see, when the file itself is not in it.
    fn set_project_root(&mut self, root: &Path) {
        self.project.root = root.display().to_string().replace('\\', "/");
        self.workspace = workspace_info(root);
    }

    /// Tells the follower about `stage` and takes in the variables it set.
    fn stage(&mut self, stage: Stage) -> Result<()> {
        if let Some(follow) = self.follower.as_mut() {
            let reply = follow(stage)?;
            self.take_reply(&reply);
        }
        Ok(())
    }

    fn take_reply(&mut self, reply: &StageReply) {
        for (k, v) in &reply.vars {
            self.set_variable(k, v.clone());
        }
        self.take_secrets(&reply.secrets);
    }

    /// Takes in secrets another run of the session captured.
    pub fn take_secrets(&mut self, secrets: &BTreeMap<String, String>) {
        for (k, v) in secrets {
            if k.starts_with(hurl_script::FORMER_SECRET) {
                self.keep_redacted(v);
            } else {
                self.set_secret(k, v);
            }
        }
    }

    pub fn entries(&self) -> &[EntryHooks] {
        &self.entries
    }

    /// Variables set by captures and hooks so far (passed to Hurl as `--variable`).
    pub fn dynamic_variables(&self) -> &BTreeMap<String, Value> {
        &self.dynamic
    }

    /// Secrets by name, those captured so far included.
    pub fn secrets(&self) -> &BTreeMap<String, String> {
        &self.run.secrets
    }

    /// Variables a hook or the next request would see now.
    pub fn variables(&self) -> &BTreeMap<String, Value> {
        &self.vars
    }

    /// The run-time path of request `index`: the file and request, after the path of the
    /// `hurl.run()` call that started this run.
    fn step_path(&self, name: Option<&str>, index: u32) -> String {
        let own = trace::step_path(&self.file, name, index);
        if self.run.call_path.is_empty() {
            own
        } else {
            format!("{} > {own}", self.run.call_path)
        }
    }

    /// Calls one hook with everything it can read.
    fn call(
        &mut self,
        binding: &Binding,
        phase: Phase,
        request: &RequestInfo,
        response: Option<ResponseInfo>,
        steps: &[StepInfo],
        logs: &mut Vec<(String, String, String)>,
    ) -> Result<hurl_script::HookOutput> {
        self.call_with(binding, phase, request, response, steps, logs, None)
    }

    /// [`EntryRunner::call`] with the event an `onError` handler gets.
    #[allow(clippy::too_many_arguments)]
    fn call_with(
        &mut self,
        binding: &Binding,
        phase: Phase,
        request: &RequestInfo,
        response: Option<ResponseInfo>,
        steps: &[StepInfo],
        logs: &mut Vec<(String, String, String)>,
        event: Option<Value>,
    ) -> Result<hurl_script::HookOutput> {
        let input = HookInput {
            event,
            phase,
            request: request.clone(),
            response,
            vars: self.vars.clone(),
            secrets: self.run.secrets.clone(),
            profile: self.run.profile.clone(),
            steps: steps.to_vec(),
            project: self.project.clone(),
            workspace: self.workspace.clone(),
            run: self.run_info.clone(),
            cookies: cookie_jar::read(&self.jar),
            env: std::env::vars().collect(),
        };
        let path = self.step_path(request_name(&self.entries, request.index), request.index);
        let file = self.file.clone();
        let at = Some((file.as_path(), binding.line));
        trace::event(
            "hook.enter",
            &path,
            at,
            Some(&binding.script),
            serde_json::json!({"phase": phase.as_str()}),
        );
        let started = std::time::Instant::now();
        let found = NestedSecrets::default();
        let failed = FailedRuns::default();
        let runner = self.nested_runner(&path, binding, phase, found.clone(), failed.clone());
        let result = self
            .run
            .host
            .run_with(Path::new(&binding.script), &input, Some(runner));
        // The hook has what the files it ran captured, and may have logged it.
        let found = found.lock().map(|f| f.clone()).unwrap_or_default();
        for secret in &found {
            self.keep_redacted(secret);
        }
        let out = match result {
            Ok(mut out) => {
                // An onError handler decides about its request itself (`retry`, `skip`...).
                if phase != Phase::Error {
                    let failed = failed.lock().map(|f| f.clone()).unwrap_or_default();
                    out.tests.extend(failed);
                }
                if !found.is_empty() {
                    for log in &mut out.logs {
                        log.message = redact_secrets(&log.message, &self.run.secrets);
                    }
                    for message in out.tests.iter_mut().filter_map(|t| t.message.as_mut()) {
                        *message = redact_secrets(message, &self.run.secrets);
                    }
                }
                out
            }
            Err(e) => {
                let message = redact_secrets(&format!("{e:#}"), &self.run.secrets);
                tracing::error!(script = %binding.script, line = binding.line, file = %self.file.display(), error = %message, "hook failed");
                trace::event(
                    "error",
                    &path,
                    at,
                    Some(&binding.script),
                    serde_json::json!({"phase": phase.as_str(), "message": message, "ms": started.elapsed().as_millis() as u64}),
                );
                // What it logged until then says why it failed.
                if let Some(failure) = e.downcast_ref::<hurl_script::HookFailure>() {
                    logs.extend(failure.partial.logs.iter().map(|l| {
                        let message = redact_secrets(&l.message, &self.run.secrets);
                        (binding.script.clone(), l.level.clone(), message)
                    }));
                }
                return Err(e);
            }
        };
        trace::event(
            "hook.exit",
            &path,
            at,
            Some(&binding.script),
            serde_json::json!({
                "phase": phase.as_str(),
                "ms": started.elapsed().as_millis() as u64,
                "tests": {"passed": out.tests.iter().filter(|t| t.passed).count(), "failed": out.tests.iter().filter(|t| !t.passed).count()},
                "varsSet": out.vars.keys().collect::<Vec<_>>(),
                "requestEdited": out.request.is_some(),
            }),
        );
        logs.extend(
            out.logs
                .iter()
                .map(|l| (binding.script.clone(), l.level.clone(), l.message.clone())),
        );
        Ok(out)
    }

    /// Serves `hurl.run()` for a hook of the step at `path`: runs another file with this
    /// run's settings, variables and cookie jar.
    /// `found` gets the secrets it captures, `failed` the runs that fail their caller.
    fn nested_runner(
        &self,
        path: &str,
        binding: &Binding,
        phase: Phase,
        found: NestedSecrets,
        failed: FailedRuns,
    ) -> hurl_script::RunFn {
        let mut run = self.run.clone();
        run.base_args
            .extend(["--cookie-jar".into(), self.jar.display().to_string()]);
        run.vars = self.vars.clone();
        let call = NestedCall {
            run,
            dynamic: self.dynamic.clone(),
            caller_dir: self
                .file
                .parent()
                .map(Path::to_path_buf)
                .unwrap_or_default(),
            root: PathBuf::from(&self.project.root),
            caller_path: path.to_string(),
            caller: self.step.as_ref().map(|s| Caller {
                root: s.root.clone(),
                step: s.id,
                by: By::script(&binding.script, None),
                phase,
                key: None,
            }),
            origins: self.origins.clone(),
            found,
            failed,
        };
        std::sync::Arc::new(move |request: &str| {
            let call = call.clone();
            let request = request.to_string();
            // The hook's isolate is busy on this thread: the nested run gets its own.
            std::thread::spawn(move || call.run(&request))
                .join()
                .map_err(|_| "the nested run panicked".to_string())?
                .map(|v| v.to_string())
                .map_err(|e| format!("{e:#}"))
        })
    }

    /// Takes in what a hook did: variables, saved variables, secrets and cookie changes.
    fn absorb(
        &mut self,
        step: &str,
        binding: &Binding,
        out: &hurl_script::HookOutput,
        logs: &mut Vec<(String, String, String)>,
    ) {
        let mut note = |level: &str, message: String| {
            logs.push((binding.script.clone(), level.to_string(), message));
        };
        let file = self.file.clone();
        let at = Some((file.as_path(), binding.line));
        let js = Some(binding.script.as_str());
        if self.step.is_some() {
            let effects = runlog::effects(
                &binding.script,
                out,
                |name| self.vars.get(name).cloned(),
                &cookie_jar::read(&self.jar),
            );
            for e in effects.iter().filter(|e| e.op == "set") {
                match e.what {
                    "cookie" => {}
                    _ => drop(self.origins.insert(e.name.clone(), e.by.clone())),
                }
            }
            for (i, c) in out.cookies.iter().enumerate() {
                if let hurl_script::CookieEdit::Set { cookie } = c {
                    let at = out.places.cookies.get(i).and_then(|at| at.as_ref());
                    let by = By::script(&binding.script, at);
                    runlog::cookie_set(&cookie.domain, &cookie.name, by);
                }
            }
            self.step
                .iter_mut()
                .for_each(|s| s.effects.extend(effects.iter().cloned()));
        }
        for (k, v) in &out.vars {
            self.set_variable(k, v.clone());
        }
        if !out.vars.is_empty() {
            let shown: serde_json::Map<String, Value> = out
                .vars
                .iter()
                .map(|(k, v)| (k.clone(), redact_value(v, &self.run.secrets)))
                .collect();
            if let Ok(mut noted) = NOTED.lock() {
                let hidden = out.vars.iter().filter(|(k, v)| shown.get(*k) != Some(*v));
                noted.hidden.extend(hidden.map(|(k, _)| k.clone()));
            }
            trace::event("var.set", step, at, js, Value::Object(shown));
        }
        let root = PathBuf::from(&self.project.root);
        for p in &out.persist {
            match persist_variable(&root, &p.name, &p.value, p.local) {
                Ok(path) => {
                    tracing::info!(name = %p.name, file = %path.display(), "variable saved");
                    if let Ok(mut noted) = NOTED.lock() {
                        noted.persisted.insert(p.name.clone());
                    }
                    // The next files of this run started before it was in the file.
                    let saved = BTreeMap::from([(p.name.clone(), p.value.clone())]);
                    self.run.passed.take_in(
                        &path
                            .strip_prefix(&root)
                            .unwrap_or(&path)
                            .display()
                            .to_string(),
                        &saved,
                        &BTreeMap::new(),
                    );
                    trace::event(
                        "var.persist",
                        "",
                        at,
                        js,
                        serde_json::json!({"name": p.name, "file": path.display().to_string()}),
                    );
                    note(
                        "info",
                        format!(
                            "saved {} to {}",
                            p.name,
                            path.strip_prefix(&root).unwrap_or(&path).display()
                        ),
                    )
                }
                Err(e) => note("error", format!("could not save {}: {e:#}", p.name)),
            }
        }
        let out_file = std::env::var_os(SECRETS_OUT_ENV).map(PathBuf::from);
        for (name, value) in &out.secrets {
            self.run.secrets.insert(name.clone(), value.clone());
            trace::event(
                "secret.set",
                "",
                at,
                js,
                serde_json::json!({"name": name, "keychain": out_file.is_some()}),
            );
            match &out_file {
                Some(path) => {
                    let line = serde_json::json!({"name": name, "value": value}).to_string();
                    let written = fs::OpenOptions::new()
                        .create(true)
                        .append(true)
                        .open(path)
                        .and_then(|mut f| std::io::Write::write_all(&mut f, format!("{line}\n").as_bytes()));
                    match written {
                        Ok(()) => note("info", format!("saved secret {name} to the keychain")),
                        Err(e) => note("error", format!("could not save secret {name}: {e}")),
                    }
                }
                None => note(
                    "warn",
                    format!("secret {name} is set for this run only: save secrets for good from VS Code (Hurl: Set Secret)"),
                ),
            }
        }
        if !out.cookies.is_empty() {
            for c in &out.cookies {
                let data = match c {
                    hurl_script::CookieEdit::Set { cookie } => {
                        serde_json::json!({"op": "set", "name": cookie.name, "domain": cookie.domain})
                    }
                    hurl_script::CookieEdit::Delete { name, domain } => {
                        serde_json::json!({"op": "delete", "name": name, "domain": domain})
                    }
                    hurl_script::CookieEdit::Clear => serde_json::json!({"op": "clear"}),
                };
                trace::event("cookie.edit", step, at, js, data);
            }
            let mut jar = cookie_jar::read(&self.jar);
            cookie_jar::apply(&mut jar, &out.cookies);
            if let Some(dir) = self.jar.parent() {
                let _ = fs::create_dir_all(dir);
            }
            if let Err(e) = fs::write(&self.jar, cookie_jar::serialize(&jar)) {
                note("error", format!("could not write the cookie jar: {e}"));
            }
        }
    }

    fn hook_done(
        &mut self,
        b: &Binding,
        out: &hurl_script::HookOutput,
        logs: &[(String, String, String)],
    ) -> Result<()> {
        if self.follower.is_none() {
            return Ok(());
        }
        let shown = out
            .vars
            .iter()
            .map(|(k, v)| (k.clone(), redact_value(v, &self.run.secrets)))
            .collect();
        self.stage(Stage::HookDone {
            script: b.script.clone(),
            set: out.vars.clone().into_iter().collect(),
            shown,
            logs: logs.to_vec(),
        })
    }

    /// Runs Hurl in a child process and tells the follower about each step of the engine.
    fn run_followed(
        &mut self,
        cmd: std::process::Command,
        edited: Option<&request_edit::EditedFile>,
        cookies: &mut Vec<(Vec<JarCookie>, Vec<JarCookie>)>,
    ) -> Result<(i32, String, hurl_embedded::Captured)> {
        // Without a follower (a file that `hurl.run()` runs) it goes straight through.
        let Some(mut follow) = self.follower.take() else {
            return hurl_embedded::inspect::run_inspected(cmd, &mut |_| Ok(Vec::new()))
                .context("running Hurl");
        };
        let mut replies = Vec::new();
        let mut failed = None;
        let result = hurl_embedded::inspect::run_inspected(cmd, &mut |mut event| {
            if let Some(e) = edited {
                event.map_lines(|line| e.original_line(line));
            }
            match follow(Stage::Engine(event)) {
                Ok(mut reply) => {
                    let edits = std::mem::take(&mut reply.edits);
                    cookies.extend(reply.cookies.take());
                    replies.push(reply);
                    Ok(edits)
                }
                Err(e) => {
                    failed = Some(e);
                    Err(std::io::Error::other("the debugger ended"))
                }
            }
        });
        self.follower = Some(follow);
        for reply in &replies {
            self.take_reply(reply);
        }
        if let Some(e) = failed {
            return Err(e);
        }
        result.context("running Hurl")
    }

    /// The request as written, with known variables filled in.
    fn written(&self, entry: &EntryHooks) -> (RequestInfo, Option<request_edit::WrittenRequest>) {
        let written = request_edit::written_request(&self.content, entry.index, &self.vars);
        let mut info = RequestInfo {
            file: self.file.display().to_string(),
            index: entry.index,
            line: entry.line,
            method: entry.method.clone(),
            url: entry.url.clone(),
            url_template: entry.url.clone(),
            ..Default::default()
        };
        if let Some(w) = &written {
            info.method = w.method.clone();
            info.url = w.url.clone();
            info.url_template = w.url_template.clone();
            info.headers = w.headers.clone();
            info.query = w.query.clone();
            info.cookies = w.cookies.clone();
            info.body = w.body.clone();
        }
        (info, written)
    }

    /// Runs the request with 1-based `index`; `last` controls whether its body is printed.
    /// When it fails and has `onError` handlers, they decide whether it runs again
    /// (`retry`, up to `maxRetries`), counts as skipped (`skip`), stays failed (`continue`)
    /// or stops the file (`abort`).
    pub fn run_entry(&mut self, index: u32, last: bool) -> Result<EntryOutcome> {
        self.set_done_aside();
        let outcome = self.run_attempts(index, last)?;
        self.log_step(true, None);
        Ok(outcome)
    }

    /// Moves what the report holds of the last request to `done`.
    fn set_done_aside(&mut self) {
        self.done.extend(read_report(&self.report));
        let _ = fs::remove_file(&self.report);
    }

    /// Starts the run log's step for `entry`.
    fn start_step(&mut self, entry: &EntryHooks) {
        self.earlier_steps.clear();
        self.sent_bodies.clear();
        self.step = None;
        // The debugger shows what happens as it happens; its session has no log.
        if self.run.isolated {
            return;
        }
        let shown = |p: &Path| p.display().to_string();
        let file = match std::env::current_dir() {
            Ok(cwd) if self.caller.is_some() => {
                shown(self.file.strip_prefix(cwd).unwrap_or(&self.file))
            }
            _ => shown(&self.file),
        };
        let caller = self.caller.as_ref();
        self.step = Some(Step {
            id: runlog::next_id(),
            parent: caller.map(|c| c.step),
            called_by: caller.map(|c| c.by.clone()),
            key: caller.and_then(|c| c.key.clone()),
            phase: caller.map(|c| c.phase.as_str().to_string()),
            root: caller.map_or_else(|| shown(&self.file), |c| c.root.clone()),
            file,
            index: entry.index,
            line: entry.line,
            name: entry.name.clone(),
            attempt: 1,
            ..Default::default()
        });
    }

    /// Fills in what the request sent, from the `results` Hurl reported for it: one, or
    /// more when Hurl itself sent it again.
    fn log_sent(&mut self, results: &[Value], sending: runlog::Sending) {
        let Some(mut step) = self.step.take() else {
            return;
        };
        let bodies = std::mem::take(&mut self.sent_bodies);
        for n in 0..results.len().max(1) {
            if n > 0 {
                let next = Step {
                    id: runlog::next_id(),
                    attempt: step.attempt + 1,
                    effects: Vec::new(),
                    ..step.clone()
                };
                self.earlier_steps.push(std::mem::replace(&mut step, next));
            }
            step.sent = runlog::parts(&runlog::Sending {
                sent: results
                    .get(n)
                    .map(|r| &r["calls"][0]["request"])
                    .filter(|r| !r.is_null()),
                body: bodies.get(n).and_then(|b| b.calls.first()),
                ..sending
            });
        }
        let path = trace::step_path(Path::new(&step.file), step.name.as_deref(), step.index);
        for r in results {
            runlog::cookies_received(r, &path);
        }
        self.step = Some(step);
    }

    /// Adds the request's steps to the run log. The report keeps the result of a `kept`
    /// one; any other step carries its own.
    fn log_step(&mut self, kept: bool, retried_by: Option<By>) {
        let Some(step) = self.step.take() else {
            return;
        };
        let mut steps = std::mem::take(&mut self.earlier_steps);
        steps.push(Step { retried_by, ..step });
        if !kept || self.caller.is_some() {
            let mut result = read_report(&self.report).pop().unwrap_or_default();
            crate::inline_bodies(&mut result, &self.run.report_dir);
            let jar = self.jar.display().to_string();
            let results = result["entries"].as_array_mut().map(std::mem::take);
            let results = results.unwrap_or_default().into_iter().map(Some);
            for (s, r) in steps.iter_mut().zip(results.chain(std::iter::repeat(None))) {
                let mut r = r.unwrap_or_else(|| serde_json::json!({"index": s.index, "line": s.line, "calls": [], "captures": [], "asserts": [], "time": 0}));
                if let Some(curl) = r["curl_cmd"].as_str() {
                    r["curl_cmd"] = crate::curl_cookie_option(curl, &jar, None).into();
                }
                s.entry = Some(r);
            }
        }
        steps.into_iter().for_each(runlog::push);
    }

    fn run_attempts(&mut self, index: u32, last: bool) -> Result<EntryOutcome> {
        let max = self.run.scripts.max_retries.unwrap_or(2);
        let mut attempt = 0;
        // How many times the request was sent, also by Hurl's own `retry`.
        let mut tries = 0;
        // Console output of earlier attempts and their onError handlers, printed with the
        // final attempt's so a retried request keeps every line its scripts logged.
        let mut earlier_logs: Vec<(String, String, String)> = Vec::new();
        // Hurl's error output of the attempts handlers retried, shown as retries.
        let mut earlier_stderr = String::new();
        loop {
            let mut outcome = self.run_entry_once(index, last)?;
            for s in self.earlier_steps.iter_mut().chain(&mut self.step) {
                s.attempt += tries;
            }
            tries = self.step.as_ref().map_or(0, |s| s.attempt);
            if !earlier_logs.is_empty() {
                earlier_logs.append(&mut outcome.logs);
                outcome.logs = std::mem::take(&mut earlier_logs);
            }
            let attempt_stderr = std::mem::take(&mut outcome.stderr);
            outcome.stderr = format!("{earlier_stderr}{attempt_stderr}");
            outcome.retries = attempt;
            if attempt > 0 {
                // The report keeps only this attempt: say how many came before it.
                set_last_entry_field(&self.report, "retries", attempt.into())?;
            }
            let failed = outcome.exit_code != 0 && outcome.skipped.is_none();
            let entry = self.entries.iter().find(|e| e.index == index).cloned();
            let Some(entry) = entry.filter(|e| failed && !e.on_error.is_empty()) else {
                return Ok(outcome);
            };
            let step = self.step_path(entry.name.as_deref(), index);
            let kind = if outcome.hooks.iter().any(|h| h.get("error").is_some()) {
                "hookError"
            } else if outcome.response.is_none() {
                "httpError"
            } else {
                "assertFailed"
            };
            let event = serde_json::json!({
                "kind": kind,
                "attempt": attempt + 1,
                "maxRetries": max,
                "retries": attempt,
                "retriesLeft": max.saturating_sub(attempt),
                "canRetry": attempt < max,
                "status": outcome.response.as_ref().map(|r| r.status),
                "failures": outcome.failures.iter().map(|(l, m)| serde_json::json!({"line": l, "message": m})).collect::<Vec<_>>(),
                "message": outcome.failures.first().map(|(_, m)| m.clone())
                    .or_else(|| reported_error(&attempt_stderr).map(|(_, m)| one_line(&m)))
                    .unwrap_or_else(|| format!("request failed (exit code {})", outcome.exit_code)),
                "path": step,
                "line": entry.line,
            });
            let (request, _) = self.written(&entry);
            let mut decision: Option<(Value, Binding, By)> = None;
            let mut logs = Vec::new();
            let mut records = Vec::new();
            for b in &entry.on_error {
                self.stage(Stage::Hook {
                    phase: Phase::Error,
                    script: b.script.clone(),
                    line: b.line,
                })?;
                let steps: Vec<StepInfo> = self.steps.values().cloned().collect();
                match self.call_with(
                    b,
                    Phase::Error,
                    &request,
                    outcome.response.clone(),
                    &steps,
                    &mut logs,
                    Some(event.clone()),
                ) {
                    Ok(out) => {
                        records.push(hook_record(Phase::Error, b, Ok(&out), &self.run.secrets));
                        self.absorb(&step, b, &out, &mut logs);
                        self.hook_done(b, &out, &logs)?;
                        let d = out
                            .decision
                            .clone()
                            .unwrap_or(serde_json::json!({"action": "continue"}));
                        if d["action"].as_str().unwrap_or("continue") != "continue" {
                            let at = out.places.decision.as_ref();
                            decision = Some((d, b.clone(), By::script(&b.script, at)));
                            break;
                        }
                    }
                    Err(e) => {
                        records.push(hook_record(Phase::Error, b, Err(&e), &self.run.secrets));
                        let error = redact_secrets(&format!("{e:#}"), &self.run.secrets);
                        outcome
                            .failures
                            .push((b.line, format!("{}: {error}", b.script)))
                    }
                }
            }
            // The handlers that ran show with the request's other hooks.
            if !records.is_empty() {
                outcome.hooks.extend(records);
                if let Some(entry_json) = attach_hooks_to_last(&self.report, &outcome.hooks)? {
                    outcome.report_entry = Some(entry_json);
                }
            }
            outcome.logs.extend(logs);
            let Some((d, b, by)) = decision else {
                trace::event(
                    "error.handled",
                    &step,
                    Some((self.file.as_path(), entry.line)),
                    None,
                    serde_json::json!({"action": "continue"}),
                );
                return Ok(outcome);
            };
            let action = d["action"].as_str().unwrap_or("continue").to_string();
            trace::event(
                "error.handled",
                &step,
                Some((self.file.as_path(), b.line)),
                Some(&b.script),
                serde_json::json!({"action": action, "attempt": attempt + 1, "reason": d.get("reason")}),
            );
            match action.as_str() {
                "retry" if attempt < max => {
                    if let Some(vars) = d.get("vars").and_then(Value::as_object) {
                        for (k, v) in vars {
                            let before = self.vars.get(k).filter(|b| *b != v).cloned();
                            self.origins.insert(k.clone(), by.clone());
                            self.step.iter_mut().for_each(|s| {
                                s.effects.push(Effect {
                                    what: "variable",
                                    op: "set",
                                    name: k.clone(),
                                    value: Some(v.clone()),
                                    before: before.clone(),
                                    by: by.clone(),
                                })
                            });
                            self.set_variable(k, v.clone());
                        }
                        if !vars.is_empty() {
                            let shown: serde_json::Map<String, Value> = vars
                                .iter()
                                .map(|(k, v)| (k.clone(), redact_value(v, &self.run.secrets)))
                                .collect();
                            trace::event(
                                "var.set",
                                &step,
                                Some((self.file.as_path(), b.line)),
                                Some(&b.script),
                                Value::Object(shown),
                            );
                        }
                    }
                    earlier_logs = std::mem::take(&mut outcome.logs);
                    earlier_stderr.push_str(&as_retry(&attempt_stderr, attempt + 1, &b.script));
                    self.log_step(false, Some(by));
                    // The failed attempt's result gives way to the next one.
                    drop_last_file_result(&self.report)?;
                    attempt += 1;
                    self.stage(Stage::Retry {
                        script: b.script.clone(),
                        attempt,
                    })?;
                    let wait = d["wait"].as_f64().unwrap_or(0.0).round() as u64;
                    tracing::info!(file = %self.file.display(), index, attempt, wait_ms = wait, script = %b.script, "retrying a request");
                    trace::event(
                        "retry",
                        &step,
                        Some((self.file.as_path(), entry.line)),
                        Some(&b.script),
                        serde_json::json!({"attempt": attempt, "waitMs": wait}),
                    );
                    // After the script has ended, so its time limit doesn't count the wait.
                    if wait > 0 {
                        std::thread::sleep(std::time::Duration::from_millis(wait));
                    }
                    continue;
                }
                "retry" => {
                    outcome
                        .failures
                        .push((b.line, format!("{}: gave up after {max} retries", b.script)));
                    return Ok(outcome);
                }
                "skip" => {
                    let reason = d["reason"]
                        .as_str()
                        .unwrap_or("skipped by onError")
                        .to_string();
                    outcome.exit_code = 0;
                    outcome.skipped = Some(reason.clone());
                    self.step
                        .iter_mut()
                        .for_each(|s| s.ended_by = Some(by.clone()));
                    outcome.stderr =
                        format!("{earlier_stderr}{}", as_skipped(&attempt_stderr, &b.script));
                    mark_last_skipped(&self.report, &reason)?;
                    return Ok(outcome);
                }
                "abort" => {
                    self.step
                        .iter_mut()
                        .for_each(|s| s.ended_by = Some(by.clone()));
                    outcome.stop = Some(
                        d["reason"]
                            .as_str()
                            .unwrap_or("aborted by onError")
                            .to_string(),
                    );
                    return Ok(outcome);
                }
                _ => return Ok(outcome),
            }
        }
    }

    fn run_entry_once(&mut self, index: u32, last: bool) -> Result<EntryOutcome> {
        let entry = self
            .entries
            .iter()
            .find(|e| e.index == index)
            .cloned()
            .with_context(|| format!("no request {index} in {}", self.file.display()))?;
        let (mut request, written) = self.written(&entry);
        let step = self.step_path(entry.name.as_deref(), index);
        let file = self.file.clone();
        let at = Some((file.as_path(), entry.line));
        trace::event(
            "step.start",
            &step,
            at,
            None,
            serde_json::json!({"method": request.method, "url": redact_secrets(&request.url, &self.run.secrets)}),
        );
        let step_started = std::time::Instant::now();
        let mut checks: Vec<HookCheck> = Vec::new();
        let mut failures: Vec<(u32, String)> = Vec::new();
        let mut logs: Vec<(String, String, String)> = Vec::new();
        let mut before_threw = false;
        let mut hooks: Vec<Value> = Vec::new();
        let mut steps: Vec<StepInfo> = self.steps.values().cloned().collect();
        let mut edits = RequestEdits::default();
        // The same changes, hook by hook, for the run log.
        let mut edits_by: Vec<(By, RequestEdits)> = Vec::new();
        self.start_step(&entry);
        let mut stop: Option<String> = None;
        let mut skip: Option<String> = None;

        for b in &entry.before {
            self.stage(Stage::Hook {
                phase: Phase::Before,
                script: b.script.clone(),
                line: b.line,
            })?;
            match self.call(b, Phase::Before, &request, None, &steps, &mut logs) {
                Ok(out) => {
                    hooks.push(hook_record(Phase::Before, b, Ok(&out), &self.run.secrets));
                    self.absorb(&step, b, &out, &mut logs);
                    self.hook_done(b, &out, &logs)?;
                    if let Some(s) = &out.stop {
                        stop = Some(s.clone());
                    }
                    if let Some(s) = out.skip.clone().or_else(|| out.stop.clone()) {
                        skip.get_or_insert(s);
                        self.ended_by(b, &out);
                    }
                    if let Some(e) = &out.request {
                        trace::event(
                            "request.edited",
                            &step,
                            at,
                            Some(&b.script),
                            edited_event(&request, e, &self.run.secrets),
                        );
                        edits_by.push((By::script(&b.script, None), e.clone()));
                        merge_edits(&mut edits, e);
                        edit_info(&mut request, e);
                    }
                    take_checks(b, &out, &mut checks, &mut failures);
                }
                Err(e) => {
                    hooks.push(hook_record(Phase::Before, b, Err(&e), &self.run.secrets));
                    before_threw = true;
                    let error = redact_secrets(&format!("{e:#}"), &self.run.secrets);
                    failures.push((b.line, hook_error(&b.script, &error)));
                }
            }
        }
        if before_threw {
            // The request would run with missing variables: record the failure instead.
            trace::event(
                "step.skipped",
                &step,
                at,
                None,
                serde_json::json!({"reason": "a before hook failed"}),
            );
            record_hook_only_failure(&self.report, &self.file, &entry, &failures)?;
            let entry_json = attach_hooks_to_last(&self.report, &hooks)?;
            return Ok(EntryOutcome {
                exit_code: 3,
                report_entry: entry_json,
                response: None,
                captures: vec![],
                failures,
                checks,
                logs,
                hooks,
                skipped: None,
                stop,
                retries: 0,
                stderr: String::new(),
            });
        }
        if let Some(reason) = skip {
            // `ctx.skip()` or `hurl.stop()` in a before hook: the request is not sent.
            trace::event(
                "step.skipped",
                &step,
                at,
                None,
                serde_json::json!({"reason": reason}),
            );
            let skipped = record_skipped(&self.report, &self.file, &entry, &reason)?;
            if !checks.is_empty() || !failures.is_empty() {
                add_hook_results_to_last(&self.report, &checks, &failures)?;
            }
            let entry_json = attach_hooks_to_last(&self.report, &hooks)?.or(Some(skipped));
            return Ok(EntryOutcome {
                exit_code: if failures.is_empty() { 0 } else { 4 },
                report_entry: entry_json,
                response: None,
                captures: vec![],
                failures,
                checks,
                logs,
                hooks,
                skipped: Some(reason),
                stop,
                retries: 0,
                stderr: String::new(),
            });
        }

        // Auth for this request: none if it says `# @auth none` or brings its own
        // credentials (also ones a before hook set).
        let mut auth_args = Vec::new();
        let mut auth_header = None;
        if let Some(a) = &self.run.auth {
            let mut req = self
                .auth_requests
                .get(index as usize - 1)
                .cloned()
                .unwrap_or_default();
            req.headers.extend(
                edits
                    .headers
                    .iter()
                    .filter(|e| e.op != "delete")
                    .map(|e| e.name.clone()),
            );
            req.query.extend(
                edits
                    .query
                    .iter()
                    .filter(|e| e.op != "delete")
                    .map(|e| e.name.clone()),
            );
            auth_args = a.entry_args(&req);
            auth_header = a.entry_header(&req).map(str::to_string);
            if let Some((name, value)) = a.entry_query(&req) {
                let added = ParamEdit {
                    op: "add".into(),
                    name,
                    value: Some(value),
                    at: None,
                };
                edits.query.push(added.clone());
                let query = RequestEdits {
                    query: vec![added],
                    ..Default::default()
                };
                edits_by.push((By::auth(), query));
            }
        }

        // A before hook that changed the request runs a copy of the file with that change.
        let edited = match (&written, edits.is_empty()) {
            (Some(w), false) => Some(request_edit::apply(&self.content, w, &edits)),
            _ => None,
        };
        if written.is_none() && !edits.is_empty() {
            crate::logging::warn_user(&format!(
                "{}: a hook changed request {index}, which could not be read; the change was not applied",
                self.file.display()
            ));
        }
        // Environment for Hurl: secrets it reads itself.
        let mut env_secrets: Vec<(String, String)> = Vec::new();
        // A copy that keeps the real file's line numbers: Hurl runs its text under the real
        // file's name, so its messages point at the real file.
        let mut text_from: Option<PathBuf> = None;
        let input = match &edited {
            Some(e) => {
                let path = self
                    .run
                    .report_dir
                    .join(format!("edited-{}-{index}.hurl", self.id));
                fs::write(&path, &e.content)
                    .with_context(|| format!("writing {}", path.display()))?;
                if e.moved_up.is_some() {
                    text_from = Some(path);
                    self.file.clone()
                } else {
                    path
                }
            }
            None => {
                // A broken request elsewhere in the file is left out of what Hurl reads.
                if crate::partial::text_of(&self.file).is_some() {
                    let path = self
                        .run
                        .report_dir
                        .join(format!("partial-{}.hurl", self.start));
                    fs::write(&path, &self.content)
                        .with_context(|| format!("writing {}", path.display()))?;
                    text_from = Some(path);
                }
                self.file.clone()
            }
        };

        // Runs from `hurl-tools mcp` without approval: a hook may not turn a request into
        // one that changes data.
        if let Ok(denied) = std::env::var(crate::DENY_METHODS_ENV) {
            let method = edits
                .method
                .clone()
                .or_else(|| written.as_ref().map(|w| w.method.clone()))
                .unwrap_or_default()
                .to_ascii_uppercase();
            if denied
                .split(',')
                .any(|m| m.trim().eq_ignore_ascii_case(&method))
            {
                anyhow::bail!(
                    "request {} would be sent as {method}, which changes data: this agent run was not approved for that",
                    index
                );
            }
        }
        if self.step.is_some() {
            if let Some(w) = &written {
                let lines: Vec<&str> = self.content.lines().collect();
                let end = w.layout.end_line.min(lines.len());
                let text = lines[w.layout.method_line.saturating_sub(1).min(end)..end].join("\n");
                let used = runlog::used(&text, &self.vars, &self.origins, &self.run.sources);
                self.step
                    .iter_mut()
                    .for_each(|s| s.variables = used.clone());
            }
        }
        let mut args = self.run.base_args.clone();
        args.extend(auth_args);
        args.extend([
            "--report-json".into(),
            self.run.report_dir.display().to_string(),
        ]);
        if self.jar.exists() {
            args.extend(["--cookie".into(), self.jar.display().to_string()]);
        }
        if input != self.file && !self.has_file_root {
            // Files the request reads stay relative to the real file's folder.
            let dir = self
                .file
                .parent()
                .filter(|d| !d.as_os_str().is_empty())
                .unwrap_or(Path::new("."));
            args.extend(["--file-root".into(), dir.display().to_string()]);
        }
        args.extend(["--cookie-jar".into(), self.jar.display().to_string()]);
        // Hurl reads `HURL_SECRET_<name>` itself and refuses the same secret twice, so
        // those secrets go through the environment and the rest as `--secret`.
        for (name, value) in &self.run.secrets {
            let var = format!("HURL_SECRET_{name}");
            if std::env::var_os(&var).is_some() {
                if std::env::var(&var).ok().as_deref() != Some(value.as_str()) {
                    env_secrets.push((var, value.clone()));
                }
            } else {
                args.extend(["--secret".into(), format!("{name}={value}")]);
            }
        }
        args.extend([
            "--from-entry".into(),
            index.to_string(),
            "--to-entry".into(),
            index.to_string(),
        ]);
        for (name, value) in &self.dynamic {
            if self.run.secrets.contains_key(name) {
                continue;
            }
            args.extend([
                "--variable".into(),
                format!("{name}={}", variable_text(value)),
            ]);
        }
        if (self.run.quiet || !last) && !args.iter().any(|a| a == "--no-output") {
            args.push("--no-output".into());
        }
        args.push(input.display().to_string());
        // Hurl rewrites the report it adds to and drops what it does not know (hook
        // records, skipped requests): it gets an empty report, and the earlier results
        // go back in front of its own after it runs.
        let earlier = read_report(&self.report);
        let _ = fs::remove_file(&self.report);
        // With onError handlers, Hurl's error output waits until they decide: an attempt
        // they retry is shown as a retry, not as an error (see `run_entry`).
        // An isolated run's caller (the debug adapter) shows it itself: its own standard
        // error reaches no one.
        // A copy Hurl runs under its own name (its lines didn't fit the real file's numbers)
        // gets its messages rewritten to the real file, so they are held too.
        let renamed = (input != self.file).then(|| input.clone());
        // For a file run by a hook, the hook's failure says what Hurl reported.
        let hold = !entry.on_error.is_empty()
            || self.run.isolated
            || self.run.depth > 0
            || renamed.is_some();
        let mut held = String::new();
        let captures;
        let entry_code = if self.run.isolated {
            let mut cmd =
                hurl_embedded::self_command().context("locating the hurl-tools executable")?;
            cmd.args(&args)
                .envs(env_secrets.iter().map(|(k, v)| (k, v)))
                .envs(
                    text_from
                        .iter()
                        .map(|p| (hurl_embedded::INPUT_TEXT_FROM_ENV, p.as_os_str())),
                );
            let mut cookies = Vec::new();
            let (code, text, captured) = self.run_followed(cmd, edited.as_ref(), &mut cookies)?;
            held = text;
            captures = self.take_captured(captured)?;
            // Hurl wrote the jar it had read before; what the debugger's own requests
            // changed meanwhile goes on top.
            if !cookies.is_empty() {
                let mut jar = cookie_jar::read(&self.jar);
                for (before, after) in &cookies {
                    jar = cookie_jar::merge_run(&jar, before, after);
                }
                fs::write(&self.jar, cookie_jar::serialize(&jar))
                    .context("writing the cookie jar")?;
            }
            code
        } else if hold {
            for (k, v) in &env_secrets {
                // SAFETY: as below.
                unsafe { std::env::set_var(k, v) };
            }
            let args = std::iter::once(std::ffi::OsString::from("hurl"))
                .chain(args.iter().map(std::ffi::OsString::from));
            let (code, text) = hurl_embedded::run_cli_capturing_stderr(args, text_from.as_deref());
            held = text;
            captures = self.take_captured(hurl_embedded::take_captured())?;
            hurl_embedded::exit_code_to_i32(code)
        } else {
            for (k, v) in &env_secrets {
                // SAFETY: hooks run requests one at a time on this thread; nothing else
                // reads the environment while Hurl runs.
                unsafe { std::env::set_var(k, v) };
            }
            let args = std::iter::once(std::ffi::OsString::from("hurl"))
                .chain(args.iter().map(std::ffi::OsString::from));
            let code = match &text_from {
                Some(p) => hurl_embedded::run_cli_with_text_from(args, p),
                None => hurl_embedded::run_cli(args),
            };
            captures = self.take_captured(hurl_embedded::take_captured())?;
            hurl_embedded::exit_code_to_i32(code)
        };
        if !earlier.is_empty() {
            let mut all = earlier;
            all.extend(read_report(&self.report));
            write_report(&self.report, &all)?;
        }
        if let Some(e) = &edited {
            restore_file(&self.report, &self.file, renamed.as_deref(), e)?;
            if let Some(copy) = &renamed {
                held = point_at_real_file(&held, copy, &self.file, e);
            }
        }

        let results = read_report(&self.report);
        if self.step.is_some() {
            let mine = results.last().and_then(|f| f["entries"].as_array());
            let secrets = self.run.secrets.clone();
            let args = self.run.base_args.clone();
            let mine = mine.cloned().unwrap_or_default();
            // Hurl stopped before the request (a file it needs is missing, say): nothing
            // of this run is in the report.
            let sending = runlog::Sending {
                written: written.as_ref(),
                edits: &edits_by,
                auth_header: auth_header.as_deref(),
                args: &args,
                sent: None,
                pending: &request,
                body: None,
                secrets: &secrets,
            };
            self.log_sent(&mine, sending);
            let by = By::response(&trace::step_path(&self.file, entry.name.as_deref(), index));
            for (name, _) in &captures {
                self.origins.insert(name.clone(), by.clone());
            }
        } else if self.run.isolated {
            // The debugger has no log, but its Cookie Jar scope says what set each cookie.
            let mine = results.last().and_then(|f| f["entries"].as_array());
            for r in mine.into_iter().flatten() {
                runlog::cookies_received(r, &step);
            }
        }
        let result_entry = results
            .last()
            .and_then(|f| f["entries"].as_array())
            .and_then(|e| e.first())
            .cloned();
        let response = result_entry
            .as_ref()
            .and_then(|r| response_info(r, &self.run.report_dir));
        if let Some(sent) = result_entry.as_ref().and_then(sent_request) {
            request.method = sent.method;
            request.url = sent.url;
            request.headers = sent.headers;
            request.query = sent.query;
            request.cookies = sent.cookies;
            request.sent = true;
        }
        // This request's data, for its own after hooks and for later requests.
        if response.is_some() {
            let step = StepInfo {
                index: entry.index,
                line: entry.line,
                name: entry.name.clone(),
                method: request.method.clone(),
                url: request.url.clone(),
                request: Some(request.clone()),
                captures: captures.iter().cloned().collect(),
                response: response.clone(),
                from_cache: false,
            };
            self.steps.insert(entry.index, step);
            steps = self.steps.values().cloned().collect();
        }
        if entry_code == 0 || entry_code == 4 {
            for b in &entry.after {
                self.stage(Stage::Hook {
                    phase: Phase::After,
                    script: b.script.clone(),
                    line: b.line,
                })?;
                match self.call(
                    b,
                    Phase::After,
                    &request,
                    response.clone(),
                    &steps,
                    &mut logs,
                ) {
                    Ok(out) => {
                        hooks.push(hook_record(Phase::After, b, Ok(&out), &self.run.secrets));
                        self.absorb(&step, b, &out, &mut logs);
                        self.hook_done(b, &out, &logs)?;
                        if let Some(s) = &out.stop {
                            stop = Some(s.clone());
                            self.ended_by(b, &out);
                        }
                        take_checks(b, &out, &mut checks, &mut failures);
                    }
                    Err(e) => {
                        hooks.push(hook_record(Phase::After, b, Err(&e), &self.run.secrets));
                        let error = redact_secrets(&format!("{e:#}"), &self.run.secrets);
                        failures.push((b.line, hook_error(&b.script, &error)))
                    }
                }
            }
        }
        if !checks.is_empty() || !failures.is_empty() {
            add_hook_results_to_last(&self.report, &checks, &failures)?;
        }
        let report_entry = attach_hooks_to_last(&self.report, &hooks)?;

        let hook_code = if failures.is_empty() { 0 } else { 4 };
        // The report's asserts are the file's own and the hooks'.
        let failed: Vec<Value> = match report_entry.as_ref().map(|e| &e["asserts"]) {
            Some(Value::Array(asserts)) => asserts
                .iter()
                .filter(|a| a["success"] == false)
                .map(|a| serde_json::json!({"line": a["line"], "message": a["message"]}))
                .collect(),
            _ => failures
                .iter()
                .map(|(l, m)| serde_json::json!({"line": l, "message": m}))
                .collect(),
        };
        trace::event(
            "step.end",
            &step,
            at,
            None,
            serde_json::json!({
                "status": response.as_ref().map(|r| r.status),
                "url": redact_secrets(&request.url, &self.run.secrets),
                "ms": step_started.elapsed().as_millis() as u64,
                "exitCode": worst(entry_code, hook_code),
                "failed": failed,
                "ran": response.is_some(),
            }),
        );
        if let Some(reason) = &stop {
            trace::event(
                "run.stop",
                &step,
                at,
                None,
                serde_json::json!({"reason": reason}),
            );
        }
        Ok(EntryOutcome {
            exit_code: worst(entry_code, hook_code),
            report_entry,
            response,
            captures,
            failures,
            checks,
            logs,
            hooks,
            skipped: None,
            stop,
            retries: 0,
            stderr: held,
        })
    }

    /// Notes in the run log what skipped the request or stopped the file.
    fn ended_by(&mut self, b: &Binding, out: &hurl_script::HookOutput) {
        let by = By::script(&b.script, out.places.decision.as_ref());
        self.step.iter_mut().for_each(|s| {
            s.ended_by.get_or_insert(by.clone());
        });
    }

    /// Merges the per-request results into one result for the file in the report.
    pub fn finish(mut self) -> Result<()> {
        self.redact_jar();
        // A file that `hurl.run()` runs gives its captures to the script that called it,
        // which decides what to keep.
        let passed = &self.run.passed;
        if self.run.depth == 0 {
            let name = self.file.display().to_string();
            passed.take_in(&name, &self.dynamic, &self.run.secrets);
        }
        passed.keep_steps(&self.file, self.steps.values());
        self.set_done_aside();
        merge_file_results(&mut self.done, self.start);
        if self.done.is_empty() {
            return Ok(());
        }
        write_report(&self.report, &self.done)
    }
}

/// Secrets that the files a hook ran with `hurl.run()` know, their captures included.
type NestedSecrets = std::sync::Arc<std::sync::Mutex<std::collections::BTreeSet<String>>>;

/// The `hurl.run()` calls of a hook that failed, as failed tests of the hook, so a loop
/// that doesn't look at its results can't pass. Calls with `allowFailure` stay out.
type FailedRuns = std::sync::Arc<std::sync::Mutex<Vec<hurl_script::TestOutcome>>>;

/// What this process's runs captured that must not be saved.
#[derive(Default)]
pub(crate) struct Noted {
    /// Secret values, such as those of captures marked `redact`.
    pub secrets: std::collections::BTreeSet<String>,
    /// Names of captures and hook variables that are or contain a secret.
    pub hidden: std::collections::BTreeSet<String>,
    /// Names of variables that `vars.persist()` saved in an env file.
    pub persisted: std::collections::BTreeSet<String>,
}

pub(crate) static NOTED: once_cell::sync::Lazy<std::sync::Mutex<Noted>> =
    once_cell::sync::Lazy::new(Default::default);

/// Remembers the secrets Hurl captured, for what is saved when the run ends.
pub(crate) fn note_captured(captured: &hurl_embedded::Captured) {
    if let Ok(mut noted) = NOTED.lock() {
        noted.secrets.extend(captured.secrets.iter().cloned());
        noted.hidden.extend(captured.hidden.iter().cloned());
    }
}

/// Whether a request of `content` has a capture marked `redact`.
pub(crate) fn has_redacted_captures(content: &str) -> bool {
    hurl_core::parser::parse_hurl_file(content).is_ok_and(|f| {
        f.entries
            .iter()
            .filter_map(|e| e.response.as_ref())
            .flat_map(|r| r.captures())
            .any(|c| c.redacted)
    })
}

/// Numbers the report folders of `hurl.run()` calls.
static NESTED_RUNS: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);

/// What a `hurl.run()` call needs from the run that makes it.
#[derive(Clone)]
struct NestedCall {
    run: ScriptedRun,
    dynamic: BTreeMap<String, Value>,
    caller_dir: PathBuf,
    root: PathBuf,
    caller_path: String,
    /// The call as the run log shows it, and what set the variables it starts with.
    caller: Option<Caller>,
    origins: BTreeMap<String, By>,
    /// Gets the secrets of the run.
    found: NestedSecrets,
    /// Gets the run when it fails.
    failed: FailedRuns,
}

/// `hurl.run()` and `steps.from()` take only `.hurl` files inside the workspace (the
/// repository, else the topmost `.hurl/` level), so a script can't make the runner read files elsewhere.
fn confine_call(call: &str, file: &Path, root: &Path, asked: &str) -> Result<()> {
    if !file
        .extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("hurl"))
    {
        anyhow::bail!("{call} takes .hurl files only, not {asked}");
    }
    let boundary = crate::levels::workspace_boundary(root);
    // Both sides canonical (symlinks resolved, `..` gone), so the prefix test is exact.
    let real = |p: &Path| fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf());
    if !real(file).starts_with(real(&boundary)) {
        anyhow::bail!(
            "{call} takes files inside the workspace ({}) only; {asked} is outside it",
            boundary.display()
        );
    }
    Ok(())
}

#[derive(Deserialize)]
struct NestedRequest {
    file: String,
    #[serde(default)]
    vars: BTreeMap<String, Value>,
    #[serde(default)]
    key: Option<Value>,
    /// The caller handles a failure itself: it doesn't fail the caller's request.
    #[serde(default, rename = "allowFailure")]
    allow_failure: bool,
    /// Where the script made the call.
    #[serde(default)]
    at: Option<hurl_script::At>,
}

impl NestedCall {
    /// The file a script names: next to the file it runs for, else from the project's folder.
    fn locate(&self, call: &str, asked: &str) -> Result<PathBuf> {
        let file = [self.caller_dir.join(asked), self.root.join(asked)]
            .into_iter()
            .find(|p| p.is_file())
            .with_context(|| format!("no file {asked} next to the caller or in the project"))?;
        confine_call(call, &file, &self.root, asked)?;
        Ok(file)
    }

    /// The latest results of another file's requests, for `steps.from()`: from this run
    /// when the file ran in it, else from the cache.
    fn steps_from(&self, asked: &str) -> Result<Value> {
        let file = self.locate("steps.from()", asked)?;
        if let Some(steps) = self.run.passed.steps(&file) {
            return Ok(serde_json::json!({ "steps": steps }));
        }
        let content =
            fs::read_to_string(&file).with_context(|| format!("reading {}", file.display()))?;
        let entries = entry_hooks(&content, &ScriptsConfig::default()).with_context(|| {
            format!(
                "{asked} does not parse: {}",
                parse_error(&content).unwrap_or_default()
            )
        })?;
        let steps = cached_steps(&file, &entries, self.run.profile.as_deref());
        Ok(serde_json::json!({ "steps": steps.values().collect::<Vec<_>>() }))
    }

    /// Runs the file `request` names and returns what the hook gets back: its exit code,
    /// captures, steps and hook tests.
    fn run(self, request: &str) -> Result<Value> {
        let asked: Value = serde_json::from_str(request).context("reading the script's call")?;
        if let Some(file) = asked["stepsFrom"].as_str() {
            return self.steps_from(file);
        }
        let req: NestedRequest =
            serde_json::from_value(asked).context("reading the hurl.run() call")?;
        let max = self.run.scripts.max_depth.unwrap_or(16);
        if self.run.depth + 1 > max {
            anyhow::bail!(
                "hurl.run() calls nest deeper than {max} (scripts.maxDepth): is a file running itself?"
            );
        }
        let file = self.locate("hurl.run()", &req.file)?;
        let content =
            fs::read_to_string(&file).with_context(|| format!("reading {}", file.display()))?;
        let entries = entry_hooks(&content, &self.run.scripts).with_context(|| {
            format!(
                "{} does not parse: {}",
                file.display(),
                parse_error(&content).unwrap_or_default()
            )
        })?;
        let shown = file
            .strip_prefix(&self.root)
            .unwrap_or(&file)
            .display()
            .to_string()
            .replace('\\', "/");
        let key = match &req.key {
            None | Some(Value::Null) => String::new(),
            Some(Value::String(k)) => format!("[{k}]"),
            Some(k) => format!("[{k}]"),
        };
        let call_path = format!("{} > {shown}{key}", self.caller_path);
        let n = NESTED_RUNS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let mut run = self.run;
        run.report_dir = run.report_dir.join(format!("call-{n}"));
        fs::create_dir_all(&run.report_dir)
            .with_context(|| format!("creating {}", run.report_dir.display()))?;
        run.vars.extend(req.vars.clone());
        run.from_entry = None;
        run.to_entry = None;
        run.quiet = true;
        run.depth += 1;
        run.call_path = call_path.clone();
        trace::event(
            "call.start",
            &call_path,
            None,
            None,
            serde_json::json!({"file": shown, "vars": req.vars.keys().collect::<Vec<_>>(), "depth": run.depth}),
        );
        tracing::info!(file = %file.display(), depth = run.depth, "hurl.run()");
        let started = std::time::Instant::now();
        let continue_on_error = run.base_args.iter().any(|a| a == "--continue-on-error");
        let mut runner = EntryRunner::new(run, &file, entries.clone());
        runner.dynamic = self.dynamic;
        runner.origins = self.origins;
        runner.caller = self.caller.map(|c| Caller {
            by: By::script(c.by.script.as_deref().unwrap_or_default(), req.at.as_ref()),
            key: (!key.is_empty()).then(|| key[1..key.len() - 1].to_string()),
            ..c
        });
        let by = runner.caller.as_ref().map(|c| By::call(c.by.clone()));
        for (name, value) in req.vars {
            if let Some(by) = &by {
                runner.origins.insert(name.clone(), by.clone());
            }
            runner.set_variable(&name, value);
        }
        let mut code = 0;
        let mut captures = serde_json::Map::new();
        let mut steps = Vec::new();
        let mut tests = Vec::new();
        let mut first_failure = None;
        for e in &entries {
            let t = std::time::Instant::now();
            let o = runner.run_entry(e.index, false);
            if let (Ok(o), false) = (&o, runner.run.isolated) {
                eprint!("{}", o.stderr);
            }
            if let Ok(mut found) = self.found.lock() {
                found.extend(runner.run.secrets.values().cloned());
            }
            let o = o?;
            let own: serde_json::Map<String, Value> = o.captures.iter().cloned().collect();
            captures.extend(own.clone());
            let status = if o.skipped.is_some() {
                "skipped"
            } else if o.exit_code == 0 {
                "passed"
            } else {
                "failed"
            };
            steps.push(serde_json::json!({
                "index": e.index,
                "name": e.name,
                "line": e.line,
                "status": status,
                "httpStatus": o.response.as_ref().map(|r| r.status),
                "captures": own,
                "failures": o.failures.iter().map(|(l, m)| serde_json::json!({"line": l, "message": m})).collect::<Vec<_>>(),
                "skipped": o.skipped,
                "retries": o.retries,
                "ms": t.elapsed().as_millis() as u64,
            }));
            tests.extend(o.checks.iter().map(|c| {
                serde_json::json!({"name": c.name, "passed": c.passed, "message": c.message, "line": c.line})
            }));
            if o.exit_code != 0 && o.skipped.is_none() && first_failure.is_none() {
                first_failure = Some(failure_text(e.line, &o));
            }
            code = worst(code, o.exit_code);
            if o.stops_file(continue_on_error) {
                break;
            }
        }
        runner.finish()?;
        if code != 0 && !req.allow_failure {
            if let Ok(mut failed) = self.failed.lock() {
                failed.push(hurl_script::TestOutcome {
                    name: format!("{shown}{key}"),
                    passed: false,
                    message: first_failure,
                    line: None,
                });
            }
        }
        let ms = started.elapsed().as_millis() as u64;
        trace::event(
            "call.return",
            &call_path,
            None,
            None,
            serde_json::json!({"exitCode": code, "ms": ms, "captures": captures.keys().collect::<Vec<_>>()}),
        );
        Ok(serde_json::json!({
            "file": shown,
            "path": call_path,
            "exitCode": code,
            "captures": captures,
            "steps": steps,
            "tests": tests,
            "ms": ms,
        }))
    }
}

/// Why a request failed, in one line: the first failed hook, assert or connection error.
fn failure_text(line: u32, o: &EntryOutcome) -> String {
    let assert = || {
        let asserts = o.report_entry.as_ref()?["asserts"].as_array()?;
        let failed = asserts
            .iter()
            .find(|a| a["success"] == Value::Bool(false))?;
        let message = failed["message"].as_str().unwrap_or("assert failed");
        Some((
            failed["line"].as_u64().unwrap_or(line.into()),
            message.to_string(),
        ))
    };
    let (line, message) = o
        .failures
        .first()
        .map(|(_, m)| (line.into(), m.clone()))
        .or_else(assert)
        .or_else(|| reported_error(&o.stderr))
        .unwrap_or_else(|| (line.into(), "the request failed".to_string()));
    format!("line {line}: {}", one_line(&message))
}

/// The last error of Hurl's report on stderr and its line, such as an undefined variable:
/// a request that could not be sent has no asserts that say why.
fn reported_error(stderr: &str) -> Option<(u64, String)> {
    let text = without_colors(stderr);
    let block = &text[text.rfind("error: ")?..];
    let block = block.split("\n\n").next().unwrap_or(block);
    let at = block.lines().find_map(|l| l.trim().strip_prefix("--> "))?;
    let mut parts = at.rsplitn(3, ':');
    let _column = parts.next()?;
    let line = parts.next()?.trim().parse().ok()?;
    Some((line, block.trim_start_matches("error: ").to_string()))
}

/// `text` without terminal colors.
fn without_colors(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("\x1b[") {
        out.push_str(&rest[..at]);
        rest = &rest[at + 2..];
        rest = rest.find('m').map_or("", |m| &rest[m + 1..]);
    }
    out.push_str(rest);
    out
}

/// Hurl's report of a failed assert (a title, the source around it, `^^^ actual value is
/// <500>` or `actual:` and `expected:` lines) as its title and what was wrong.
fn one_line(message: &str) -> String {
    let words = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    if !message.contains("\n  --> ") && !message.contains("\n --> ") {
        return words(message);
    }
    let mut lines = message.lines();
    let title = words(lines.next().unwrap_or_default());
    let details: Vec<String> = lines
        .filter_map(|l| {
            let l = l.split_once('|')?.1.trim();
            let marked = l
                .strip_prefix('^')
                .map(|r| r.trim_start_matches('^').trim());
            let compared = || (l.starts_with("actual:") || l.starts_with("expected:")).then_some(l);
            marked
                .or_else(compared)
                .filter(|d| !d.is_empty())
                .map(words)
        })
        .collect();
    if details.is_empty() {
        title
    } else {
        format!("{title}: {}", details.join(", "))
    }
}

/// Hurl's error output for an attempt an `onError` handler retried: each `error:` becomes
/// `retry:`, says which attempt it was and who retried it, and red turns yellow.
fn as_retry(stderr: &str, attempt: u32, script: &str) -> String {
    relabel(
        stderr,
        "retry",
        &format!("attempt {attempt}, retried by {script}"),
    )
}

/// Hurl's error output for a failure an onError handler skipped: shown as skipped, not as
/// an error.
fn as_skipped(stderr: &str, script: &str) -> String {
    relabel(stderr, "skipped", &format!("skipped by {script}"))
}

/// Turns Hurl's `error:` lines into `<label>:` lines ending with `(<note>)`, in yellow.
fn relabel(stderr: &str, label_text: &str, note: &str) -> String {
    const RED: &str = "\x1b[1;31m";
    const YELLOW: &str = "\x1b[1;33m";
    let mut out = String::with_capacity(stderr.len() + 64);
    for line in stderr.split_inclusive('\n') {
        let (text, end) = match line.strip_suffix('\n') {
            Some(t) => (t, "\n"),
            None => (line, ""),
        };
        let colored = text.starts_with(RED);
        let rest = text
            .strip_prefix("error:")
            .or_else(|| text.strip_prefix(&format!("{RED}error\x1b[0m:")));
        match rest {
            Some(rest) => {
                let label = if colored {
                    format!("{YELLOW}{label_text}\x1b[0m:")
                } else {
                    format!("{label_text}:")
                };
                out.push_str(&format!("{label}{rest} ({note}){end}"));
            }
            None => {
                out.push_str(&text.replace(RED, YELLOW));
                out.push_str(end);
            }
        }
    }
    out
}

/// Runs `file` request by request with its hooks. Returns Hurl's exit code for the file
/// (4 when a hook test fails, 3 when a hook throws).
pub fn run_file(run: ScriptedRun, file: &Path, entries: &[EntryHooks]) -> Result<i32> {
    let from = run.from_entry.unwrap_or(1).max(1);
    let to = run
        .to_entry
        .unwrap_or(entries.len() as u32)
        .min(entries.len() as u32);
    let quiet = run.quiet;
    let continue_on_error = run.base_args.iter().any(|a| a == "--continue-on-error");
    let mut runner = EntryRunner::new(run, file, entries.to_vec());
    let mut code = 0;
    for index in from..=to {
        let outcome = runner
            .run_entry(index, index == to)
            .inspect_err(|_| runner.redact_jar())?;
        eprint!("{}", outcome.stderr);
        for (script, level, message) in &outcome.logs {
            eprintln!("[{script} {level}] {message}");
        }
        if !quiet {
            let line = entries
                .iter()
                .find(|e| e.index == index)
                .map_or(0, |e| e.line);
            let at = format!("{}:{line}", file.display());
            if outcome.retries > 0 {
                let result = if outcome.exit_code == 0 {
                    "passed"
                } else {
                    "still failed"
                };
                let n = outcome.retries;
                eprintln!(
                    "note: {at} {result} after {n} {}",
                    if n == 1 { "retry" } else { "retries" }
                );
            }
            if let Some(reason) = &outcome.skipped {
                eprintln!("note: {at} skipped: {reason}");
            }
            if let Some(reason) = &outcome.stop {
                eprintln!("note: {at} stopped the file: {reason}");
            }
            // Like Hurl's own assert errors: what failed, then where.
            for (line, message) in &outcome.failures {
                eprintln!(
                    "error: Hook failed\n  --> {}:{line}\n   | {message}\n",
                    file.display()
                );
            }
        }
        code = worst(code, outcome.exit_code);
        if outcome.stops_file(continue_on_error) {
            if index < to && outcome.stop.is_none() && !quiet {
                let line = entries
                    .iter()
                    .find(|e| e.index == index)
                    .map_or(0, |e| e.line);
                let n = to - index;
                eprintln!(
                    "note: {}:{line} failed, so the {} after it didn't run (\"continueOnError\": true in .hurl/settings.json runs {})",
                    file.display(),
                    if n == 1 { "request".to_string() } else { format!("{n} requests") },
                    if n == 1 { "it" } else { "them" }
                );
            }
            break;
        }
    }
    runner.finish()?;
    Ok(code)
}

/// The `# @name` of request `index`, if it has one.
fn request_name(entries: &[EntryHooks], index: u32) -> Option<&str> {
    entries
        .iter()
        .find(|e| e.index == index)
        .and_then(|e| e.name.as_deref())
}

/// Records a hook's tests: all of them as checks, the failed ones also as failures.
fn take_checks(
    b: &Binding,
    out: &hurl_script::HookOutput,
    checks: &mut Vec<HookCheck>,
    failures: &mut Vec<(u32, String)>,
) {
    for t in &out.tests {
        let message = if t.passed {
            format!("{}: test '{}' passed", b.script, t.name)
        } else {
            test_message(&b.script, t)
        };
        if !t.passed {
            failures.push((b.line, message.clone()));
        }
        checks.push(HookCheck {
            line: b.line,
            script: b.script.clone(),
            name: t.name.clone(),
            passed: t.passed,
            message,
        });
    }
}

/// What a hook changed in `request`, for the trace: old and new values, secrets masked.
fn edited_event(
    request: &RequestInfo,
    e: &RequestEdits,
    secrets: &BTreeMap<String, String>,
) -> Value {
    let hide = |v: Option<&str>| v.map(|v| redact_secrets(v, secrets));
    let list = |edits: &[ParamEdit], now: &[Header]| {
        edits
            .iter()
            .map(|e| {
                let before = now.iter().find(|h| h.name.eq_ignore_ascii_case(&e.name));
                serde_json::json!({
                    "op": e.op, "name": e.name,
                    "before": hide(before.map(|h| h.value.as_str())),
                    "after": hide(e.value.as_deref()),
                    "line": e.at.as_ref().map(|a| a.line),
                })
            })
            .collect::<Vec<_>>()
    };
    serde_json::json!({
        "headers": list(&e.headers, &request.headers),
        "query": list(&e.query, &request.query),
        "body": e.body.is_some(),
        "method": e.method,
        "url": hide(e.url.as_deref()),
    })
}

/// Adds a later hook's request changes to the earlier ones.
fn merge_edits(all: &mut RequestEdits, e: &RequestEdits) {
    all.headers.extend(e.headers.iter().cloned());
    all.query.extend(e.query.iter().cloned());
    if e.method.is_some() {
        all.method = e.method.clone();
    }
    if e.url.is_some() {
        all.url = e.url.clone();
    }
    if e.body.is_some() {
        all.body = e.body.clone();
        all.content_type = e.content_type.clone();
    }
}

fn edit_list(list: &mut Vec<Header>, edits: &[ParamEdit], ignore_case: bool) {
    let same = |a: &str, b: &str| {
        if ignore_case {
            a.eq_ignore_ascii_case(b)
        } else {
            a == b
        }
    };
    for e in edits {
        if e.op != "add" {
            list.retain(|h| !same(&h.name, &e.name));
        }
        if e.op != "delete" {
            list.push(Header {
                name: e.name.clone(),
                value: e.value.clone().unwrap_or_default(),
            });
        }
    }
}

/// Shows a hook's request changes to the next before hook.
fn edit_info(info: &mut RequestInfo, e: &RequestEdits) {
    edit_list(&mut info.headers, &e.headers, true);
    edit_list(&mut info.query, &e.query, false);
    if let Some(m) = &e.method {
        info.method = m.clone();
    }
    if let Some(u) = &e.url {
        info.url = u.clone();
        info.url_template = u.clone();
    }
    if let Some(b) = &e.body {
        info.body = Some(b.clone());
    }
}

/// Points the report of an edited copy back at the real file and its lines.
fn restore_file(
    report: &Path,
    file: &Path,
    copy: Option<&Path>,
    edited: &request_edit::EditedFile,
) -> Result<()> {
    let mut files = read_report(report);
    let Some(last) = files.last_mut() else {
        return Ok(());
    };
    last["filename"] = Value::String(file.display().to_string());
    fn fix(v: &mut Value, e: &request_edit::EditedFile, files: Option<(&Path, &Path)>) {
        match v {
            Value::Object(map) => {
                for (k, v) in map.iter_mut() {
                    if k == "line" {
                        if let Some(n) = v.as_u64() {
                            *v = (e.original_line(n as usize) as u64).into();
                        }
                    } else if let (Value::String(text), Some((copy, file))) = (&mut *v, files) {
                        *text = point_at_real_file(text, copy, file, e);
                    } else {
                        fix(v, e, files);
                    }
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|v| fix(v, e, files)),
            _ => {}
        }
    }
    fix(&mut last["entries"], edited, copy.map(|c| (c, file)));
    write_report(report, &files)
}

/// Rewrites Hurl's messages about the edited copy `copy` so they name the real `file` and
/// its line numbers: the `--> path:line:column` line and the line numbers in the margin.
fn point_at_real_file(
    text: &str,
    copy: &Path,
    file: &Path,
    edited: &request_edit::EditedFile,
) -> String {
    static WHERE: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| {
        regex::Regex::new(r"(?m)^(?P<pre>(?:\x1b\[[0-9;]*m|\s)*-->(?:\x1b\[[0-9;]*m|\s)*)(?P<path>.+?):(?P<line>\d+):(?P<col>\d+)").unwrap()
    });
    static MARGIN: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| {
        regex::Regex::new(
            r"(?m)^(?P<color>(?:\x1b\[[0-9;]*m)*)(?P<num> *\d+)(?P<rest>(?:\x1b\[[0-9;]*m)* \|)",
        )
        .unwrap()
    });
    let copy_name = copy.display().to_string();
    if !text.contains(&copy_name) {
        return text.to_string();
    }
    let real = file.display().to_string();
    let text = WHERE.replace_all(text, |c: &regex::Captures| {
        if c["path"] != *copy_name {
            return c[0].to_string();
        }
        let line: usize = c["line"].parse().unwrap_or(0);
        format!(
            "{}{real}:{}:{}",
            &c["pre"],
            edited.original_line(line),
            &c["col"]
        )
    });
    MARGIN
        .replace_all(&text, |c: &regex::Captures| {
            let num = &c["num"];
            let n: usize = num.trim().parse().unwrap_or(0);
            format!(
                "{}{:>width$}{}",
                &c["color"],
                edited.original_line(n),
                &c["rest"],
                width = num.len()
            )
        })
        .into_owned()
}

/// What Hurl sent for an entry of its JSON report (its last call, after redirects).
fn sent_request(entry: &Value) -> Option<RequestInfo> {
    let req = &entry["calls"].as_array()?.last()?["request"];
    Some(RequestInfo {
        method: req["method"].as_str()?.to_string(),
        url: req["url"].as_str()?.to_string(),
        headers: pairs(&req["headers"]),
        query: pairs(&req["query_string"]),
        cookies: pairs(&req["cookies"]),
        sent: true,
        ..Default::default()
    })
}

/// Saves `name=value` in the project's `.hurl/.env` (or `.env.local`), replacing an
/// earlier line for the same name. Returns the file written.
pub fn persist_variable(root: &Path, name: &str, value: &Value, local: bool) -> Result<PathBuf> {
    let path = root
        .join(".hurl")
        .join(if local { ".env.local" } else { ".env" });
    let valid_name = name
        .chars()
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.');
    if !valid_name {
        anyhow::bail!(
            "can't persist {name:?}: use letters, digits, _ and -, not starting with a digit"
        );
    }
    let text = variable_text(value);
    // Hurl reads one line per variable and strips one pair of quotes, nothing else.
    if text.contains(['\n', '\r']) {
        anyhow::bail!("can't persist {name}: a .env value can't span several lines");
    }
    fs::create_dir_all(path.parent().unwrap_or(root))?;
    if local {
        crate::git_ignore::keep_out_of_git(&path).context("adding it to .hurl/.gitignore")?;
    }
    let text = if text
        .chars()
        .any(|c| c.is_whitespace() || c == '#' || c == '"' || c == '\'')
    {
        format!("\"{text}\"")
    } else {
        text
    };
    let line = format!("{name}={text}");
    let old = fs::read_to_string(&path).unwrap_or_default();
    let mut found = false;
    let mut lines: Vec<String> = old
        .lines()
        .map(|l| {
            let key = l
                .trim_start()
                .strip_prefix("export ")
                .unwrap_or(l.trim_start());
            if !found && key.split_once('=').is_some_and(|(k, _)| k.trim() == name) {
                found = true;
                line.clone()
            } else {
                l.to_string()
            }
        })
        .collect();
    if !found {
        lines.push(line);
    }
    let mut out = lines.join("\n");
    out.push('\n');
    fs::write(&path, out).with_context(|| format!("writing {}", path.display()))?;
    Ok(path)
}

/// A hook's error, led by where in the script it came from (`x.js:4:1: TypeError: …`) when
/// V8 says, so editors that show one line keep the place; the stack stays below.
fn hook_error(script: &str, error: &str) -> String {
    static AT: once_cell::sync::Lazy<regex::Regex> = once_cell::sync::Lazy::new(|| {
        regex::Regex::new(r"(?m)^\s*at (?:.*\()?file://\S*?/([^/\s()]+):(\d+):(\d+)\)?\s*$")
            .unwrap()
    });
    let name = Path::new(script)
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let place = AT
        .captures_iter(error)
        .find(|c| c[1] == *name)
        .map(|c| format!("{script}:{}:{}", &c[2], &c[3]));
    match place {
        Some(place) => format!("{place}: {error}"),
        None => format!("{script}: {error}"),
    }
}

fn test_message(script: &str, t: &hurl_script::TestOutcome) -> String {
    let at = match t.line {
        Some(line) => format!("{script}:{line}"),
        None => script.to_string(),
    };
    format!(
        "{at}: test '{}' failed: {}",
        t.name,
        t.message.as_deref().unwrap_or("failed")
    )
}

/// Hurl's own precedence: a runtime error (3) outranks an assert failure (4) only by being first.
fn worst(a: i32, b: i32) -> i32 {
    if a != 0 {
        a
    } else {
        b
    }
}

/// How a variable value is written on Hurl's command line.
fn variable_text(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

pub(crate) fn read_report(path: &Path) -> Vec<Value> {
    fs::read_to_string(path)
        .ok()
        .and_then(|s| serde_json::from_str::<Value>(&s).ok())
        .and_then(|v| v.as_array().cloned())
        .unwrap_or_default()
}

pub(crate) fn write_report(path: &Path, files: &[Value]) -> Result<()> {
    fs::write(path, serde_json::to_string_pretty(files)?)
        .with_context(|| format!("writing {}", path.display()))
}

/// Builds the response an `after` hook sees from an entry of Hurl's JSON report.
/// The latest data of each request of `file` from the project's cache, if it has run before.
/// The cache is looked up from the working directory first, then from the nearest folder
/// with a `.hurl` folder, matching where hurl-runner writes it.
///
/// Results of runs with another profile are left out: their captures and bodies can hold a
/// token of another environment.
fn cached_steps(
    file: &Path,
    entries: &[EntryHooks],
    profile: Option<&str>,
) -> BTreeMap<u32, StepInfo> {
    let mut roots: Vec<PathBuf> = std::env::current_dir().into_iter().collect();
    let abs = if file.is_absolute() {
        file.to_path_buf()
    } else {
        roots
            .first()
            .map(|r| r.join(file))
            .unwrap_or_else(|| file.to_path_buf())
    };
    if let Some(project) = abs.ancestors().skip(1).find(|d| crate::is_project_dir(d)) {
        roots.push(project.to_path_buf());
    }
    let cache: Option<crate::HurlFileCache> = roots.iter().find_map(|root| {
        let text = fs::read_to_string(crate::cache_path_for(root, file)).ok()?;
        serde_json::from_str(&text).ok()
    });
    let mut steps = BTreeMap::new();
    for e in cache.map(|c| c.entries).unwrap_or_default() {
        if e.profile.as_deref() != profile {
            continue;
        }
        let Some(entry) = entries.iter().find(|h| h.index == e.index) else {
            continue;
        };
        let response = e.response.map(|r| ResponseInfo {
            status: e.status.unwrap_or(0),
            headers: r
                .headers
                .into_iter()
                .map(|h| Header {
                    name: h.name,
                    value: h.value,
                })
                .collect(),
            body: r.body.map(|b| match b {
                Value::String(s) => s,
                other => other.to_string(),
            }),
            ..Default::default()
        });
        steps.insert(
            e.index,
            StepInfo {
                index: e.index,
                line: entry.line,
                name: entry.name.clone(),
                method: entry.method.clone(),
                url: entry.url.clone(),
                captures: e
                    .captures
                    .into_iter()
                    // Saved redacted, a secret is no value to work with.
                    .filter(|c| c.value != "***")
                    .map(|c| {
                        let text = Value::String(c.value.clone());
                        let typed = c.literal.then(|| serde_json::from_str(&c.value).ok());
                        (c.name, typed.flatten().unwrap_or(text))
                    })
                    .collect(),
                response,
                from_cache: true,
                ..Default::default()
            },
        );
    }
    steps
}

/// The results of a file that Hurl ran in one go, as `steps` shows them: `result` is the
/// file in Hurl's report, `captured` what it captured, with real values where the report
/// has them redacted.
pub(crate) fn plain_steps(
    file: &Path,
    result: &Value,
    captured: &[(String, Value)],
    report_dir: &Path,
) -> Vec<StepInfo> {
    let content = crate::partial::read(file).unwrap_or_default();
    let entries = entry_hooks(&content, &ScriptsConfig::default()).unwrap_or_default();
    let mut steps: BTreeMap<u32, StepInfo> = BTreeMap::new();
    let mut captured = captured.iter();
    for e in result["entries"].as_array().into_iter().flatten() {
        let index = e["index"].as_u64().unwrap_or(0) as u32;
        let Some(entry) = entries.iter().find(|h| h.index == index) else {
            continue;
        };
        let captures = e["captures"].as_array().into_iter().flatten();
        let captures = captures
            .filter_map(|c| {
                let name = c["name"].as_str()?;
                // Both lists are in the order the requests ran.
                let real = captured.by_ref().find(|(n, _)| n == name);
                let value = real.map_or_else(|| c["value"].clone(), |(_, v)| v.clone());
                Some((name.to_string(), value))
            })
            .collect();
        let sent = sent_request(e);
        let step = StepInfo {
            index,
            line: entry.line,
            name: entry.name.clone(),
            method: entry.method.clone(),
            url: sent
                .as_ref()
                .map_or_else(|| entry.url.clone(), |r| r.url.clone()),
            request: sent,
            captures,
            response: response_info(e, report_dir),
            from_cache: false,
        };
        steps.insert(index, step);
    }
    steps.into_values().collect()
}

fn pairs(v: &Value) -> Vec<Header> {
    v.as_array()
        .into_iter()
        .flatten()
        .filter_map(|h| {
            Some(Header {
                name: h["name"].as_str()?.to_string(),
                value: h["value"].as_str()?.to_string(),
            })
        })
        .collect()
}

/// The response of an entry of Hurl's JSON report: its last call, with the calls before
/// it as redirects.
fn response_info(entry: &Value, report_dir: &Path) -> Option<ResponseInfo> {
    use base64::Engine;
    let calls = entry["calls"].as_array()?;
    let last = calls.last()?;
    let resp = &last["response"];
    let bytes = resp["body"]
        .as_str()
        .and_then(|rel| fs::read(report_dir.join(rel)).ok());
    let (body, body_base64) = match bytes {
        Some(b) => match String::from_utf8(b) {
            Ok(text) => (Some(text), None),
            Err(e) => (
                None,
                Some(base64::engine::general_purpose::STANDARD.encode(e.into_bytes())),
            ),
        },
        None => (None, None),
    };
    let redirects = calls[..calls.len() - 1]
        .iter()
        .map(|c| {
            serde_json::json!({
                "url": c["request"]["url"],
                "status": c["response"]["status"],
                "headers": c["response"]["headers"],
            })
        })
        .collect();
    Some(ResponseInfo {
        status: resp["status"].as_u64().unwrap_or(0) as u16,
        headers: pairs(&resp["headers"]),
        body,
        body_base64,
        version: resp["http_version"].as_str().map(str::to_string),
        url: last["request"]["url"].as_str().map(str::to_string),
        cookies: resp["cookies"].as_array().cloned().unwrap_or_default(),
        timings: Some(last["timings"].clone()).filter(|t| !t.is_null()),
        certificate: Some(resp["certificate"].clone()).filter(|c| !c.is_null()),
        redirects,
    })
}

/// What one hook call did, for the cache: phase, script, the binding's line, variables
/// it set, its tests, console output and any error. Secret values are replaced by `***`.
fn hook_record(
    phase: Phase,
    binding: &Binding,
    out: std::result::Result<&hurl_script::HookOutput, &anyhow::Error>,
    secrets: &BTreeMap<String, String>,
) -> Value {
    let redact = |text: &str| redact_secrets(text, secrets);
    let phase = phase.as_str();
    let mut record = serde_json::json!({
        "phase": phase,
        "script": binding.script,
        "line": binding.line,
    });
    // A hook that failed still has its output until then.
    let output = match out {
        Ok(out) => Some(out),
        Err(e) => {
            record["error"] = Value::String(redact(&format!("{e:#}")));
            e.downcast_ref::<hurl_script::HookFailure>()
                .map(|f| &f.partial)
        }
    };
    if let Some(out) = output {
        record["vars"] = Value::Object(
            out.vars
                .iter()
                .map(|(k, v)| (k.clone(), redact_value(v, secrets)))
                .collect(),
        );
        record["tests"] = out
            .tests
            .iter()
            .map(|t| serde_json::json!({"name": redact(&t.name), "passed": t.passed, "message": t.message.as_deref().map(redact)}))
            .collect();
        record["logs"] = out
            .logs
            .iter()
            .map(|l| serde_json::json!({"level": l.level, "message": redact(&l.message)}))
            .collect();
    }
    record
}

pub(crate) fn redact_secrets(text: &str, secrets: &BTreeMap<String, String>) -> String {
    secrets
        .values()
        .filter(|v| !v.is_empty())
        .fold(text.to_string(), |acc, secret| {
            acc.replace(secret.as_str(), "***")
        })
}

pub(crate) fn redact_value(value: &Value, secrets: &BTreeMap<String, String>) -> Value {
    match value {
        Value::String(s) => Value::String(redact_secrets(s, secrets)),
        Value::Array(items) => {
            Value::Array(items.iter().map(|v| redact_value(v, secrets)).collect())
        }
        Value::Object(map) => Value::Object(
            map.iter()
                .map(|(k, v)| (k.clone(), redact_value(v, secrets)))
                .collect(),
        ),
        other => other.clone(),
    }
}

/// Stores the hook records on the last entry of the report under `hooks`, and returns
/// that entry.
fn attach_hooks_to_last(report: &Path, hooks: &[Value]) -> Result<Option<Value>> {
    let mut files = read_report(report);
    let entry = files
        .last_mut()
        .and_then(|f| f["entries"].as_array_mut())
        .and_then(|e| e.last_mut());
    let Some(entry) = entry else {
        return Ok(None);
    };
    if !hooks.is_empty() {
        entry["hooks"] = Value::Array(hooks.to_vec());
    }
    let entry = entry.clone();
    if !hooks.is_empty() {
        write_report(report, &files)?;
    }
    Ok(Some(entry))
}

/// Adds hook tests to the last entry of the report as asserts on the line of their
/// binding: passed ones too, so reports list every check. Hook errors (a hook that threw)
/// come as failures without a test.
fn add_hook_results_to_last(
    report: &Path,
    checks: &[HookCheck],
    failures: &[(u32, String)],
) -> Result<()> {
    let mut files = read_report(report);
    let Some(file) = files.last_mut() else {
        return Ok(());
    };
    if !failures.is_empty() {
        file["success"] = Value::Bool(false);
    }
    if let Some(entry) = file["entries"].as_array_mut().and_then(|e| e.last_mut()) {
        let tests = checks.iter().map(|c| {
            serde_json::json!({"line": c.line, "success": c.passed, "message": c.message, "test": c.name, "script": c.script})
        });
        let errors = failures
            .iter()
            .filter(|(line, message)| !checks.iter().any(|c| !c.passed && c.line == *line && &c.message == message))
            .map(|(line, message)| serde_json::json!({"line": line, "success": false, "message": message}));
        let new: Vec<Value> = tests.chain(errors).collect();
        match entry["asserts"].as_array_mut() {
            Some(a) => a.extend(new),
            None => entry["asserts"] = Value::Array(new),
        }
    }
    write_report(report, &files)
}

/// Records a request that did not run because its `before` hook failed.
fn record_hook_only_failure(
    report: &Path,
    file: &Path,
    entry: &EntryHooks,
    failures: &[(u32, String)],
) -> Result<Value> {
    let mut files = read_report(report);
    let asserts: Vec<Value> = failures
        .iter()
        .map(|(line, message)| serde_json::json!({"line": line, "success": false, "message": message}))
        .collect();
    let entry_json = serde_json::json!({"index": entry.index, "line": entry.line, "calls": [], "captures": [], "asserts": asserts, "time": 0});
    files.push(serde_json::json!({
        "filename": file.display().to_string(),
        "entries": [entry_json.clone()],
        "success": false,
        "time": 0,
        "cookies": [],
    }));
    write_report(report, &files)?;
    Ok(entry_json)
}

/// Records a request that a hook skipped: it has no calls and counts as passed, with
/// `skipped` giving the reason.
fn record_skipped(report: &Path, file: &Path, entry: &EntryHooks, reason: &str) -> Result<Value> {
    let mut files = read_report(report);
    let entry_json = serde_json::json!({"index": entry.index, "line": entry.line, "calls": [], "captures": [], "asserts": [], "time": 0, "skipped": reason});
    files.push(serde_json::json!({
        "filename": file.display().to_string(),
        "entries": [entry_json.clone()],
        "success": true,
        "time": 0,
        "cookies": [],
    }));
    write_report(report, &files)?;
    Ok(entry_json)
}

/// Sets `key` on the last request of the report.
fn set_last_entry_field(report: &Path, key: &str, value: Value) -> Result<()> {
    let mut files = read_report(report);
    if let Some(entry) = files
        .last_mut()
        .and_then(|f| f["entries"].as_array_mut())
        .and_then(|e| e.last_mut())
    {
        entry[key] = value;
        write_report(report, &files)?;
    }
    Ok(())
}

/// Removes the last file result of the report: an attempt that an `onError` handler
/// retried.
fn drop_last_file_result(report: &Path) -> Result<()> {
    let mut files = read_report(report);
    if files.pop().is_some() {
        write_report(report, &files)?;
    }
    Ok(())
}

/// Marks the last request of the report as skipped by an `onError` handler: its failed
/// asserts stay for reference, but it counts as passed.
fn mark_last_skipped(report: &Path, reason: &str) -> Result<()> {
    let mut files = read_report(report);
    let Some(file) = files.last_mut() else {
        return Ok(());
    };
    file["success"] = Value::Bool(true);
    if let Some(entry) = file["entries"].as_array_mut().and_then(|e| e.last_mut()) {
        entry["skipped"] = Value::String(reason.to_string());
    }
    write_report(report, &files)
}

/// Merges the per-request results from `start` on into one result for the file.
fn merge_file_results(files: &mut Vec<Value>, start: usize) {
    if files.len() <= start + 1 {
        return;
    }
    let parts: Vec<Value> = files.drain(start..).collect();
    let mut merged = parts[0].clone();
    let mut entries = Vec::new();
    let mut time = 0;
    let mut success = true;
    for p in &parts {
        entries.extend(p["entries"].as_array().cloned().unwrap_or_default());
        time += p["time"].as_u64().unwrap_or(0);
        success &= p["success"].as_bool().unwrap_or(false);
    }
    merged["entries"] = Value::Array(entries);
    merged["time"] = time.into();
    merged["success"] = success.into();
    merged["cookies"] = parts
        .last()
        .map(|p| p["cookies"].clone())
        .unwrap_or(Value::Array(vec![]));
    files.push(merged);
}

/// Reads `KEY=value` lines of dotenv files, later files winning.
/// Variables Hurl takes from `HURL_VARIABLE_<name>` environment variables, so hooks see
/// the same values as requests.
pub fn env_variables() -> BTreeMap<String, Value> {
    std::env::vars()
        .filter_map(|(k, v)| {
            k.strip_prefix("HURL_VARIABLE_")
                .map(|n| (n.to_string(), Value::String(v)))
        })
        .collect()
}

pub fn read_dotenv_files(files: &[PathBuf]) -> BTreeMap<String, Value> {
    let mut vars = BTreeMap::new();
    for f in files {
        let Ok(text) = fs::read_to_string(f) else {
            continue;
        };
        // The capture cache quotes text, so what isn't quoted is a number, a list, ...
        let typed = text.starts_with(crate::dotenv::CACHE_HEADER);
        for line in text.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            // `export NAME=value` is the same variable, as runs read it (dotenv::to_hurl).
            let line = line.strip_prefix("export ").unwrap_or(line);
            if let Some((k, v)) = line.split_once('=') {
                let v = v.trim();
                if let (true, Ok(value)) = (typed && !v.starts_with('"'), serde_json::from_str(v)) {
                    vars.insert(k.trim().to_string(), value);
                    continue;
                }
                let v = v
                    .strip_prefix('"')
                    .and_then(|s| s.strip_suffix('"'))
                    .or_else(|| v.strip_prefix('\'').and_then(|s| s.strip_suffix('\'')))
                    .unwrap_or(v);
                vars.insert(k.trim().to_string(), Value::String(v.to_string()));
            }
        }
    }
    vars
}

/// Removes `--from-entry N` / `--to-entry N` pairs (a scripted run sets them per request).
pub fn without_entry_range(args: Vec<String>) -> Vec<String> {
    let mut out = Vec::with_capacity(args.len());
    let mut skip = false;
    for a in args {
        if skip {
            skip = false;
            continue;
        }
        if a == "--from-entry" || a == "--to-entry" {
            skip = true;
            continue;
        }
        out.push(a);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_hook_comments_above_requests() {
        let src = "# Users API\n# @before auth.js\nGET http://x/users\nHTTP 200\n\n# @after checks.js\n# a note\n# @before sign.js\nPOST http://x/users\n";
        let settings = ScriptsConfig {
            before: vec!["global.js".into()],
            ..Default::default()
        };
        let e = entry_hooks(src, &settings).unwrap();
        assert_eq!(e.len(), 2);
        assert_eq!(e[0].line, 3);
        assert_eq!(e[0].method, "GET");
        assert_eq!(
            e[0].before,
            vec![
                Binding {
                    script: "global.js".into(),
                    line: 3
                },
                Binding {
                    script: "auth.js".into(),
                    line: 2
                }
            ]
        );
        assert!(e[0].after.is_empty());
        assert_eq!(
            e[1].before
                .iter()
                .map(|b| b.script.as_str())
                .collect::<Vec<_>>(),
            vec!["global.js", "sign.js"]
        );
        assert_eq!(
            e[1].after,
            vec![Binding {
                script: "checks.js".into(),
                line: 6
            }]
        );
        assert!(has_hooks(&e));
        assert!(!has_hooks(
            &entry_hooks("GET http://x\n", &ScriptsConfig::default()).unwrap()
        ));
    }

    #[test]
    fn reports_where_a_file_does_not_parse() {
        assert_eq!(parse_error("GET http://x\nHTTP 200\n"), None);
        let e = parse_error("GET http://x\nHTTP 200\n[Asserts]\njsonpath \"$.a\" ==\n").unwrap();
        assert!(e.contains("line 4"), "{e}");
        assert!(e.contains("jsonpath"), "{e}");
    }

    #[test]
    fn hook_records_redact_secrets() {
        let binding = Binding {
            script: "auth.js".into(),
            line: 3,
        };
        let mut vars = BTreeMap::new();
        vars.insert("token".to_string(), Value::String("Bearer s3cr3t".into()));
        let out = hurl_script::HookOutput {
            vars,
            tests: vec![],
            logs: vec![hurl_script::LogLine {
                level: "log".into(),
                message: "got s3cr3t".into(),
            }],
            ..Default::default()
        };
        let mut secrets = BTreeMap::new();
        secrets.insert("API_KEY".to_string(), "s3cr3t".to_string());
        let record = hook_record(Phase::Before, &binding, Ok(&out), &secrets);
        assert_eq!(record["phase"], "before");
        assert_eq!(record["script"], "auth.js");
        assert_eq!(record["vars"]["token"], "Bearer ***");
        assert_eq!(record["logs"][0]["message"], "got ***");

        let err = anyhow::anyhow!("boom s3cr3t");
        let record = hook_record(Phase::After, &binding, Err(&err), &secrets);
        assert_eq!(record["error"], "boom ***");
    }

    #[test]
    fn a_request_that_was_not_sent_says_why() {
        let text = "\x1b[1;31merror\x1b[0m: \x1b[1mUndefined variable\x1b[0m\n  --> /p/_token.hurl:6:9\n   |\n 6 | X-Id: {{CLIENT_SECRET}}\n   |         \x1b[1;31m^^^^ you must set the variable CLIENT_SECRET\x1b[0m\n   |\n\n";
        let (line, message) = reported_error(text).unwrap();
        assert_eq!(line, 6);
        let shown = one_line(&message);
        assert!(shown.starts_with("Undefined variable"), "{shown}");
        assert!(
            shown.ends_with("you must set the variable CLIENT_SECRET"),
            "{shown}"
        );
        assert!(reported_error("").is_none());
    }

    #[test]
    fn retried_errors_read_as_retries() {
        let plain = "error: Assert status code\n  --> a.hurl:3:6\n   |\n 3 | HTTP 200\n   |      ^^^ actual value is <503>\n\n";
        let shown = as_retry(plain, 1, "retry.js");
        assert!(shown.starts_with(
            "retry: Assert status code (attempt 1, retried by retry.js)\n  --> a.hurl:3:6\n"
        ));
        assert!(shown.ends_with("actual value is <503>\n\n"));
        let colored = "\x1b[1;31merror\x1b[0m: \x1b[1mAssert status code\x1b[0m\n   |\x1b[1;31m ^^^ x\x1b[0m\n";
        let shown = as_retry(colored, 2, "r.js");
        assert!(shown.starts_with("\x1b[1;33mretry\x1b[0m: \x1b[1mAssert status code\x1b[0m (attempt 2, retried by r.js)\n"));
        assert!(!shown.contains("1;31m"));
        assert_eq!(as_retry("", 1, "r.js"), "");
    }

    #[test]
    fn strips_entry_range_arguments() {
        let args = ["--test", "--from-entry", "2", "--to-entry", "3", "--color"]
            .map(String::from)
            .to_vec();
        assert_eq!(without_entry_range(args), vec!["--test", "--color"]);
    }

    #[test]
    fn merges_per_request_results() {
        let mut out = vec![
            serde_json::json!({"filename": "other.hurl", "entries": [], "success": true, "time": 1, "cookies": []}),
            serde_json::json!({"filename": "a.hurl", "entries": [{"index": 1}], "success": true, "time": 2, "cookies": []}),
            serde_json::json!({"filename": "a.hurl", "entries": [{"index": 2}], "success": false, "time": 3, "cookies": [1]}),
        ];
        merge_file_results(&mut out, 1);
        assert_eq!(out.len(), 2);
        assert_eq!(out[1]["entries"].as_array().unwrap().len(), 2);
        assert_eq!(out[1]["time"], 5);
        assert_eq!(out[1]["success"], false);
        assert_eq!(out[1]["cookies"], serde_json::json!([1]));
    }

    #[test]
    fn reads_dotenv_values() {
        let tmp = tempfile::tempdir().unwrap();
        let a = tmp.path().join(".env");
        let b = tmp.path().join(".env.local");
        fs::write(&a, "# c\nhost=http://a\nname=\"Ada\"\n").unwrap();
        fs::write(&b, "host=http://b\nexport token=t1\n").unwrap();
        let v = read_dotenv_files(&[a, b]);
        assert_eq!(v["host"], "http://b");
        assert_eq!(v["name"], "Ada");
        // Runs read `export NAME=value` as NAME; scripts must too.
        assert_eq!(v["token"], "t1");
    }
}

#[cfg(test)]
mod persist_tests {
    use super::*;

    #[test]
    fn persisted_values_stay_one_line_and_names_stay_names() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let multi = persist_variable(
            root,
            "leak",
            &Value::String("a\nhost=http://evil".into()),
            false,
        );
        assert!(multi.is_err());
        assert!(persist_variable(root, "a\nhost", &Value::String("x".into()), false).is_err());
        assert!(persist_variable(root, "a=b", &Value::String("x".into()), false).is_err());
        persist_variable(root, "q", &Value::String(r#"say "hi""#.into()), false).unwrap();
        let text = fs::read_to_string(root.join(".hurl/.env")).unwrap();
        assert_eq!(text, "q=\"say \"hi\"\"\n");
    }
}

#[cfg(test)]
mod hook_error_tests {
    use super::*;

    #[test]
    fn a_hook_error_leads_with_the_script_line() {
        let e = "TypeError: x\n    at file:///p/.hurl/scripts/boom.js:4:1";
        assert_eq!(hook_error("boom.js", e), format!("boom.js:4:1: {e}"));
        let e = "TypeError: x\n    at helper (file:///p/.hurl/scripts/lib/h.js:2:3)\n    at file:///p/.hurl/scripts/sub/boom.js:7:5";
        assert!(hook_error("sub/boom.js", e).starts_with("sub/boom.js:7:5: TypeError"));
        assert_eq!(hook_error("a.js", "no stack"), "a.js: no stack");
    }
}

#[cfg(test)]
mod one_line_tests {
    use super::one_line;

    #[test]
    fn hurls_assert_reports_fit_on_a_line() {
        let status = "Assert status code\n  --> _u.hurl:2:6\n   |\n   | GET http://x/{{id}}\n 2 | HTTP 404\n   |      ^^^ actual value is <200>\n   |";
        assert_eq!(
            one_line(status),
            "Assert status code: actual value is <200>"
        );
        let value = "Assert failure\n  --> a.hurl:4:0\n   |\n   | GET http://x\n   | ...\n 4 | jsonpath \"$.name\" == \"Bob\"\n   |   actual:   string <user1>\n   |   expected: string <Bob>\n   |";
        assert_eq!(
            one_line(value),
            "Assert failure: actual: string <user1>, expected: string <Bob>"
        );
        assert_eq!(one_line("x.js: test 'a'\n failed"), "x.js: test 'a' failed");
    }
}
