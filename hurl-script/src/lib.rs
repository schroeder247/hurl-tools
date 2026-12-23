//! JavaScript hooks for Hurl files.
//!
//! A hook is an ES module in the project's `.hurl/scripts/` folder that exports `before()`
//! and/or `after()`. Each call runs in a fresh V8 isolate with no file system, network or
//! process access; it can only import other modules from the scripts folder. A hook reads
//! the request, the last response, variables and secrets, sets variables for later
//! requests, and records `test()` results. Hooks are stopped after a time limit.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
#[cfg(feature = "v8")]
use std::rc::Rc;
#[cfg(feature = "v8")]
use std::sync::mpsc;
use std::time::Duration;

#[cfg(feature = "v8")]
use anyhow::{anyhow, Context};
use anyhow::{bail, Result};
#[cfg(feature = "v8")]
use deno_core::error::ModuleLoaderError;
#[cfg(feature = "v8")]
use deno_core::v8;
#[cfg(feature = "v8")]
use deno_core::{
    resolve_import, FsModuleLoader, JsRuntime, ModuleLoadOptions, ModuleLoadReferrer,
    ModuleLoadResponse, ModuleLoader, ModuleResolveResponse, ModuleSource, ModuleSourceCode,
    ModuleSpecifier, ModuleType, OpState, PollEventLoopOptions, ResolutionKind, RuntimeOptions,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

pub mod crypto;
#[cfg(all(feature = "v8", target_os = "linux", target_env = "gnu"))]
mod glibc_compat;
#[cfg(feature = "v8")]
mod inspector;
pub mod plain;
pub mod profile_files;
#[cfg(feature = "v8")]
mod url_ops;

#[cfg(feature = "v8")]
const PRELUDE: &str = include_str!("js/prelude.js");

/// Default limit for one hook call.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

/// The most heap one hook may use. Past it the hook is stopped with an error; without a
/// limit V8 aborts the whole process when it runs out of memory.
pub const HEAP_LIMIT: usize = 512 * 1024 * 1024;

/// When a hook runs relative to its request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Before,
    After,
    /// An `@onError` handler: runs when a request or its hooks fail, and decides what next.
    #[serde(rename = "onError")]
    Error,
}

impl Phase {
    pub fn as_str(self) -> &'static str {
        match self {
            Phase::Before => "before",
            Phase::After => "after",
            Phase::Error => "onError",
        }
    }
}

/// The request a hook belongs to. Before it is sent, its parts are as written in the
/// `.hurl` file with known `{{variables}}` filled in; after, they are what Hurl sent.
#[derive(Debug, Clone, Default, Serialize)]
pub struct RequestInfo {
    pub file: String,
    /// 1-based entry index.
    pub index: u32,
    /// 1-based line of the request.
    pub line: u32,
    pub method: String,
    /// The URL with known variables filled in (after sending: the URL Hurl sent).
    pub url: String,
    /// The URL as written, with `{{variables}}` not replaced.
    #[serde(rename = "urlTemplate")]
    pub url_template: String,
    pub headers: Vec<Header>,
    /// Query parameters, from the URL and `[Query]` sections.
    pub query: Vec<Header>,
    /// Cookies from `[Cookies]` (after sending: every cookie Hurl sent).
    pub cookies: Vec<Header>,
    /// The body as text, if the request has one and it is text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body: Option<String>,
    /// True once the request has been sent: the fields above are then what went out.
    pub sent: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Header {
    pub name: String,
    pub value: String,
}

/// The response an `after` hook sees.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ResponseInfo {
    pub status: u16,
    pub headers: Vec<Header>,
    /// The body as text; `None` for binary bodies.
    pub body: Option<String>,
    /// A binary body, base64-encoded.
    #[serde(rename = "bodyBase64", skip_serializing_if = "Option::is_none")]
    pub body_base64: Option<String>,
    /// HTTP version, such as `HTTP/2`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    /// The URL of the final response, after redirects.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// Cookies the response set: name, value and attributes.
    pub cookies: Vec<Value>,
    /// Hurl's timings in microseconds (`total`, `connect`, ...).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timings: Option<Value>,
    /// The server's TLS certificate (subject, issuer, start/expire date, serial number).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub certificate: Option<Value>,
    /// Responses that redirected before this one: url, status and headers.
    pub redirects: Vec<Value>,
}

/// Another request of the same file, with its latest response: from this run when it
/// already ran, else from the project's cache (`.hurl/cache/`).
#[derive(Debug, Clone, Default, Serialize)]
pub struct StepInfo {
    /// 1-based position in the file.
    pub index: u32,
    pub line: u32,
    /// The request's name from a `# @name <name>` comment above it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub method: String,
    pub url: String,
    /// What was sent, when the request ran in this run.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub request: Option<RequestInfo>,
    /// Captures of the request, by name.
    pub captures: BTreeMap<String, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response: Option<ResponseInfo>,
    /// True when the data comes from an earlier run's cache rather than this run.
    #[serde(rename = "fromCache")]
    pub from_cache: bool,
}

/// A cookie of the project's jar (`.hurl/cache/cookies.txt`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct JarCookie {
    pub domain: String,
    /// True when the cookie is also sent to subdomains of `domain`.
    #[serde(rename = "includeSubdomains", default)]
    pub include_subdomains: bool,
    #[serde(default = "root_path")]
    pub path: String,
    #[serde(default)]
    pub secure: bool,
    #[serde(rename = "httpOnly", default)]
    pub http_only: bool,
    /// Unix time in seconds; 0 for a session cookie.
    #[serde(default)]
    pub expires: i64,
    pub name: String,
    #[serde(default)]
    pub value: String,
}

fn root_path() -> String {
    "/".into()
}

/// The project a hook runs in: its folder, profile and resolved variables.
#[derive(Debug, Clone, Default, Serialize)]
pub struct ProjectInfo {
    /// The folder that holds `.hurl/`.
    pub root: String,
    /// Where the project sits in its workspace, like `apis/pets` ("." at the top).
    pub scope: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// Variables before this run changed any: env files, settings, profile, environment.
    pub variables: BTreeMap<String, Value>,
    /// Where each variable comes from, such as `.env.local` or `profile dev`.
    pub sources: BTreeMap<String, String>,
    /// For `workspace`: each level above the project, the top first (`{root, variables}`).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub levels: Vec<Value>,
}

/// The run a hook belongs to.
#[derive(Debug, Clone, Default, Serialize)]
pub struct RunInfo {
    /// Identifies this run; the same for every hook of one run.
    pub id: String,
    /// The `.hurl` file, relative to the project when it is inside it.
    pub file: String,
    /// When the run started (RFC 3339).
    #[serde(rename = "startedAt")]
    pub started_at: String,
    /// `linux`, `macos` or `windows`.
    pub os: String,
    pub arch: String,
    /// True when a CI environment variable is set.
    pub ci: bool,
    #[serde(rename = "hurlVersion")]
    pub hurl_version: String,
    #[serde(rename = "toolsVersion")]
    pub tools_version: String,
}

/// Everything a hook call receives.
#[derive(Debug, Clone, Serialize)]
pub struct HookInput {
    pub phase: Phase,
    pub request: RequestInfo,
    pub response: Option<ResponseInfo>,
    pub vars: BTreeMap<String, Value>,
    pub secrets: BTreeMap<String, String>,
    pub profile: Option<String>,
    /// Every request of the file that has data, this one included once it has a response.
    pub steps: Vec<StepInfo>,
    pub project: ProjectInfo,
    /// The top level of the workspace, when the project sits under one (`workspace.variables`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub workspace: Option<ProjectInfo>,
    pub run: RunInfo,
    /// The project's cookie jar as it is now.
    pub cookies: Vec<JarCookie>,
    /// The process environment, for `hurl.getEnv()`.
    pub env: BTreeMap<String, String>,
    /// For `onError`: what failed (kind, message, failures, status, attempt).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event: Option<Value>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TestOutcome {
    pub name: String,
    pub passed: bool,
    #[serde(default)]
    pub message: Option<String>,
    /// The line of the script a failure came from, when V8 knows it.
    #[serde(default)]
    pub line: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LogLine {
    pub level: String,
    pub message: String,
}

/// The place in a script that did something: the script's name relative to its scripts
/// folder (a module a hook imports counts as itself) and the 1-based line.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
pub struct At {
    pub script: String,
    pub line: u32,
}

/// Where a hook did what it did, for the run log.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct Places {
    /// The last `vars.set` or `vars.persist` of each variable.
    #[serde(default)]
    pub vars: BTreeMap<String, At>,
    #[serde(default)]
    pub secrets: BTreeMap<String, At>,
    /// One for each of [`HookOutput::cookies`], in the same order.
    #[serde(default)]
    pub cookies: Vec<Option<At>>,
    /// Where `skip()`, `hurl.stop()`, `retry()` or `abort()` was called.
    #[serde(default)]
    pub decision: Option<At>,
}

/// One change to a header or query parameter list.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
pub struct ParamEdit {
    /// `set` (replace every one of that name), `add` or `delete`.
    pub op: String,
    pub name: String,
    #[serde(default)]
    pub value: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub at: Option<At>,
}

/// How a `before` hook changed its request.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
pub struct RequestEdits {
    #[serde(default)]
    pub method: Option<String>,
    #[serde(default)]
    pub url: Option<String>,
    #[serde(default)]
    pub headers: Vec<ParamEdit>,
    #[serde(default)]
    pub query: Vec<ParamEdit>,
    /// The new body, as text.
    #[serde(default)]
    pub body: Option<String>,
    /// A Content-Type to add when the request has none (set for JSON bodies).
    #[serde(rename = "contentType", default)]
    pub content_type: Option<String>,
    /// Where `method`, `url` and `body` were last set.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub at: BTreeMap<String, At>,
}

impl RequestEdits {
    pub fn is_empty(&self) -> bool {
        *self == RequestEdits::default()
    }
}

/// A variable a hook asked to save to the project's `.env` or `.env.local`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Persist {
    pub name: String,
    pub value: Value,
    /// True for `.env.local` (not committed), false for `.env`.
    #[serde(default)]
    pub local: bool,
}

/// A change to the cookie jar.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(tag = "op", rename_all = "lowercase")]
pub enum CookieEdit {
    Set {
        cookie: JarCookie,
    },
    Delete {
        name: String,
        #[serde(default)]
        domain: Option<String>,
    },
    Clear,
}

/// What a hook call produced.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
pub struct HookOutput {
    /// Variables the hook set, for this and later requests.
    #[serde(default)]
    pub vars: BTreeMap<String, Value>,
    #[serde(default)]
    pub tests: Vec<TestOutcome>,
    /// Console output, with secret values replaced by `***`.
    #[serde(default)]
    pub logs: Vec<LogLine>,
    /// Changes to the request (only from `before` hooks).
    #[serde(default)]
    pub request: Option<RequestEdits>,
    /// Variables to save to the project's env files.
    #[serde(default)]
    pub persist: Vec<Persist>,
    /// Secrets the hook set, by name.
    #[serde(default)]
    pub secrets: BTreeMap<String, String>,
    /// Changes to the cookie jar, in order.
    #[serde(default)]
    pub cookies: Vec<CookieEdit>,
    /// `ctx.skip(reason)` in a before hook: don't send this request.
    #[serde(default)]
    pub skip: Option<String>,
    /// `hurl.stop(reason)`: run no more requests of this file.
    #[serde(default)]
    pub stop: Option<String>,
    /// What an `onError` handler returned: `{ action: "retry" | "skip" | "continue" | "abort", ... }`.
    #[serde(default)]
    pub decision: Option<Value>,
    #[serde(default)]
    pub places: Places,
}

/// Starts the JavaScript engine. V8 must start on a thread that outlives, and is an
/// ancestor of, every thread that runs scripts: a program that runs hooks on several
/// threads calls this first on its main one.
pub fn start_engine() {
    #[cfg(all(feature = "v8", not(test)))]
    JsRuntime::init_platform(None);
}

/// Runs a `.hurl` file for `hurl.run()` in a hook: gets the request as JSON
/// (`{ file, vars, key, profile }`) and returns the result as JSON, or an error message.
pub type RunFn = std::sync::Arc<dyn Fn(&str) -> std::result::Result<String, String> + Send + Sync>;

/// The `hurl.run()` op: hands the request to the runner the call was given.
#[cfg(feature = "v8")]
#[deno_core::op2]
#[string]
fn op_hurl_run(state: &mut OpState, #[string] request: String) -> String {
    let result = match state.try_borrow::<RunFn>() {
        Some(run) => run(&request),
        None => Err("hurl.run() is not available here".to_string()),
    };
    match result {
        Ok(json) => json,
        Err(message) => serde_json::json!({ "__error": message }).to_string(),
    }
}

/// Where a script called the function that asks, as `lib/sign.js:4` (its URL below
/// `scripts_url`), or an empty string. It walks V8's own frames: making the text of an
/// `Error`'s stack takes most of a millisecond, which a loop would pay every time.
#[cfg(feature = "v8")]
#[deno_core::op2]
#[string]
fn op_hurl_place(scope: &mut v8::PinScope, #[string] scripts_url: &str) -> String {
    let Some(stack) = v8::StackTrace::current_stack_trace(scope, 16) else {
        return String::new();
    };
    (0..stack.get_frame_count())
        .filter_map(|i| stack.get_frame(scope, i))
        .find_map(|frame| {
            let url = frame.get_script_name(scope)?.to_rust_string_lossy(scope);
            let script = url.strip_prefix(scripts_url)?;
            (!script.ends_with("__hurl_hook__.js"))
                .then(|| format!("{script}:{}", frame.get_line_number()))
        })
        .unwrap_or_default()
}

#[cfg(feature = "v8")]
deno_core::extension!(
    hurl_ops,
    ops = [
        op_hurl_run,
        op_hurl_place,
        crypto::ops::op_hurl_digest,
        crypto::ops::op_hurl_hmac,
        crypto::ops::op_hurl_hmac_verify,
        crypto::ops::op_hurl_random,
        url_ops::op_hurl_url_parse,
        url_ops::op_hurl_url_set,
        url_ops::op_hurl_query_parse,
        url_ops::op_hurl_query_encode,
    ]
);

impl HookOutput {
    pub fn failed_tests(&self) -> impl Iterator<Item = &TestOutcome> {
        self.tests.iter().filter(|t| !t.passed)
    }
}

/// A hook that failed: it threw, or was stopped.
#[derive(Debug, Clone)]
pub struct HookFailure {
    pub message: String,
    /// The console output and `test()` results from before it failed.
    pub partial: HookOutput,
}

impl std::fmt::Display for HookFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for HookFailure {}

/// A hook waiting for a JavaScript debugger.
#[derive(Debug, Clone, PartialEq)]
pub struct DebugTarget {
    /// The inspector's WebSocket URL (Chrome DevTools Protocol).
    pub ws_url: String,
    /// The script, relative to the scripts folder.
    pub script: String,
    pub phase: Phase,
}

/// Lets a debugger attach to each hook call: `on_wait` is told where to connect, and the
/// hook waits up to `attach_timeout` for it, then runs without one. While a debugger is
/// attached the hook has no time limit, so it can stop at breakpoints.
#[derive(Clone)]
pub struct Debugging {
    pub on_wait: std::sync::Arc<dyn Fn(&DebugTarget) + Send + Sync>,
    pub attach_timeout: Duration,
}

impl std::fmt::Debug for Debugging {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Debugging")
            .field("attach_timeout", &self.attach_timeout)
            .finish_non_exhaustive()
    }
}

/// Runs hooks from one scripts folder.
#[derive(Debug, Clone)]
pub struct ScriptHost {
    scripts_dir: PathBuf,
    /// Scripts folders of the workspace levels above, nearest first: a hook that is not
    /// in `scripts_dir` is looked up there.
    inherited: Vec<PathBuf>,
    timeout: Duration,
    debugging: Option<Debugging>,
}

impl ScriptHost {
    /// `scripts_dir` is usually `<project>/.hurl/scripts`; hooks and their imports must live in it.
    pub fn new(scripts_dir: impl Into<PathBuf>) -> Self {
        Self {
            scripts_dir: scripts_dir.into(),
            inherited: Vec::new(),
            timeout: DEFAULT_TIMEOUT,
            debugging: None,
        }
    }

    /// Offers each hook call to a JavaScript debugger (see [`Debugging`]).
    pub fn with_debugging(mut self, debugging: Debugging) -> Self {
        self.debugging = Some(debugging);
        self
    }

    pub fn without_debugging(mut self) -> Self {
        self.debugging = None;
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    /// Also looks hooks up in these scripts folders of upper workspace levels, nearest
    /// first, so a workspace can share hooks (auth, logging) with its projects.
    pub fn with_inherited_dirs(mut self, dirs: Vec<PathBuf>) -> Self {
        self.inherited = dirs;
        self
    }

    pub fn scripts_dir(&self) -> &Path {
        &self.scripts_dir
    }

    /// Resolves a script named in a `.hurl` file or settings (`auth.js`, `scripts/auth.js`
    /// or an absolute path) to a file inside the scripts folder, or else inside an
    /// inherited one.
    pub fn resolve_script(&self, name: &str) -> Result<PathBuf> {
        self.locate(name).map(|(_, p)| p)
    }

    /// The script and the scripts folder it is in (its imports must stay in that folder).
    fn locate(&self, name: &str) -> Result<(PathBuf, PathBuf)> {
        let trimmed = name.trim().trim_start_matches("./");
        let mut any_dir = false;
        for dir in std::iter::once(&self.scripts_dir).chain(&self.inherited) {
            let Ok(root) = dir.canonical() else {
                continue;
            };
            any_dir = true;
            let candidates = [
                PathBuf::from(trimmed),
                dir.join(trimmed),
                dir.join(trimmed.strip_prefix("scripts/").unwrap_or(trimmed)),
            ];
            for c in candidates {
                if let Ok(p) = c.canonical() {
                    if p.starts_with(&root) && p.is_file() {
                        return Ok((root, p));
                    }
                }
            }
        }
        if !any_dir {
            bail!("scripts folder {} not found", self.scripts_dir.display());
        }
        if self.inherited.is_empty() {
            bail!("script {name} not found in {}", self.scripts_dir.display())
        }
        bail!(
            "script {name} not found in {} or the workspace levels above",
            self.scripts_dir.display()
        )
    }

    /// Runs `script` for `input.phase`: a plain script top to bottom, or the `phase`
    /// function a module script exports.
    pub fn run(&self, script: &Path, input: &HookInput) -> Result<HookOutput> {
        self.run_with(script, input, None)
    }

    /// Like [`ScriptHost::run`], with `runner` serving `hurl.run()` calls of the hook.
    pub fn run_with(
        &self,
        script: &Path,
        input: &HookInput,
        runner: Option<RunFn>,
    ) -> Result<HookOutput> {
        let (root, script) = self.locate(&script.to_string_lossy())?;
        #[cfg(feature = "v8")]
        {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .context("starting the script runtime")?;
            let started = std::time::Instant::now();
            let mut partial = HookOutput::default();
            let result = rt.block_on(self.run_async(&root, &script, input, runner, &mut partial));
            tracing::debug!(
                script = %display_name(&root, &script),
                phase = input.phase.as_str(),
                ms = started.elapsed().as_millis() as u64,
                ok = result.is_ok(),
                "hook ran"
            );
            let mut output = result.map_err(|e| {
                let text = format!("{e:#}");
                let file = script
                    .file_name()
                    .map(|n| n.to_string_lossy().into_owned())
                    .unwrap_or_default();
                let source = std::fs::read_to_string(&script).unwrap_or_default();
                let text = plain::clean_error(&text);
                let message = match plain::explain(&source, input.phase.as_str(), &text, &file) {
                    Some(hint) => format!("{hint}: {text}"),
                    None => text,
                };
                redact(&mut partial, &input.secrets);
                anyhow::Error::new(HookFailure { message, partial })
            })?;
            redact(&mut output, &input.secrets);
            Ok(output)
        }
        #[cfg(not(feature = "v8"))]
        {
            let _ = (input, runner);
            bail!(
                "cannot run {}: this build of hurl-tools has no JavaScript engine",
                display_name(&root, &script)
            )
        }
    }

    #[cfg(feature = "v8")]
    async fn run_async(
        &self,
        root: &Path,
        script: &Path,
        input: &HookInput,
        runner: Option<RunFn>,
        partial: &mut HookOutput,
    ) -> Result<HookOutput> {
        // A plain script (no exports) is served wrapped; see `plain`.
        let plain = std::fs::read_to_string(script)
            .ok()
            .filter(|src| plain::is_plain(src))
            .and_then(|src| {
                ModuleSpecifier::from_file_path(script).ok().map(|url| {
                    let code = plain::wrap_with_map(&src, url.as_str());
                    (url, code)
                })
            });
        let mut runtime = JsRuntime::new(RuntimeOptions {
            module_loader: Some(Rc::new(SandboxLoader {
                root: root.to_path_buf(),
                plain,
            })),
            inspector: self.debugging.is_some(),
            is_main: true,
            extensions: vec![hurl_ops::init()],
            create_params: Some(deno_core::v8::CreateParams::default().heap_limits(0, HEAP_LIMIT)),
            ..Default::default()
        });
        // Near the heap limit: stop the hook (it fails with an error) and give V8 room to
        // unwind, instead of letting it abort the process.
        let out_of_memory = Rc::new(std::cell::Cell::new(false));
        {
            let handle = runtime.v8_isolate().thread_safe_handle();
            let flag = out_of_memory.clone();
            runtime.add_near_heap_limit_callback(move |current, _initial| {
                flag.set(true);
                handle.terminate_execution();
                current * 2
            });
        }
        if let Some(runner) = runner {
            runtime.op_state().borrow_mut().put::<RunFn>(runner);
        }
        runtime
            .execute_script("hurl:prelude", PRELUDE)
            .map_err(|e| anyhow!("{e}"))?;

        // Offer the call to a debugger; once one attaches, wait for it to set its
        // breakpoints (Runtime.runIfWaitingForDebugger) before running the hook.
        let mut attached = false;
        if let Some(debugging) = &self.debugging {
            let endpoint = inspector::listen(runtime.inspector().get_session_sender())
                .context("opening the script debugger endpoint")?;
            (debugging.on_wait)(&DebugTarget {
                ws_url: endpoint.url.clone(),
                script: display_name(root, script),
                phase: input.phase,
            });
            attached = endpoint
                .connected
                .recv_timeout(debugging.attach_timeout)
                .is_ok();
            if attached {
                runtime
                    .inspector()
                    .wait_for_runtime_run_if_waiting_for_debugger();
            }
        }

        // Stop runaway hooks: terminate the isolate after the time limit. A hook paused
        // in a debugger has none.
        let handle = runtime.v8_isolate().thread_safe_handle();
        let (done_tx, done_rx) = mpsc::channel::<()>();
        let (stop_tx, mut stop_rx) = tokio::sync::oneshot::channel::<()>();
        let timeout = if attached {
            Duration::from_secs(60 * 60 * 24)
        } else {
            self.timeout
        };
        let watchdog = std::thread::spawn(move || {
            if done_rx.recv_timeout(timeout).is_err() {
                handle.terminate_execution();
                let _ = stop_tx.send(());
                return true;
            }
            false
        });

        // Terminating stops code that runs. A hook that waits for a timer runs none, so the
        // wait ends here too.
        let result = {
            use std::{future::Future, pin::Pin, task::Poll};
            let mut hook = std::pin::pin!(self.evaluate(&mut runtime, root, script, input));
            std::future::poll_fn(|cx| {
                if let Poll::Ready(result) = hook.as_mut().poll(cx) {
                    return Poll::Ready(result);
                }
                match Pin::new(&mut stop_rx).poll(cx) {
                    Poll::Ready(Ok(())) => Poll::Ready(Err(anyhow!("stopped"))),
                    _ => Poll::Pending,
                }
            })
            .await
        };
        let _ = done_tx.send(());
        let timed_out = watchdog.join().unwrap_or(false);
        if result.is_err() || timed_out {
            // A stopped script leaves the engine stopped; its output is still there.
            runtime.v8_isolate().cancel_terminate_execution();
            *partial = partial_output(&mut runtime).unwrap_or_default();
        }
        if out_of_memory.get() {
            bail!(
                "{} ran out of memory (hooks may use up to {} MB)",
                display_name(root, script),
                HEAP_LIMIT / (1024 * 1024)
            );
        }
        if timed_out {
            bail!(
                "{} timed out after {} ms, counting the files it runs with hurl.run(). \
                 Raise scripts.timeoutMs in .hurl/settings.json to give it longer",
                display_name(root, script),
                self.timeout.as_millis()
            );
        }
        if attached {
            linger_for_debugger(&runtime);
        }
        result
    }

    #[cfg(feature = "v8")]
    async fn evaluate(
        &self,
        runtime: &mut JsRuntime,
        root: &Path,
        script: &Path,
        input: &HookInput,
    ) -> Result<HookOutput> {
        let script_url =
            ModuleSpecifier::from_file_path(script).map_err(|_| anyhow!("bad script path"))?;
        let main_url = ModuleSpecifier::from_file_path(root.join("__hurl_hook__.js"))
            .map_err(|_| anyhow!("bad scripts folder"))?;
        let mut payload = serde_json::to_value(input)?;
        payload["script"] = Value::String(display_name(root, script));
        payload["scriptsUrl"] = Value::String(
            ModuleSpecifier::from_directory_path(root)
                .map(|u| u.to_string())
                .unwrap_or_default(),
        );
        let code = format!(
            "import * as hook from {url};\nglobalThis.__hurlResult = await globalThis.__hurlInvoke(hook, {raw});\n",
            url = serde_json::to_string(script_url.as_str())?,
            raw = serde_json::to_string(&payload.to_string())?,
        );
        let id = runtime
            .load_main_es_module_from_code(&main_url, code)
            .await
            .map_err(|e| anyhow!("{e}"))?;
        let eval = runtime.mod_evaluate(id);
        runtime
            .run_event_loop(PollEventLoopOptions::default())
            .await
            .map_err(|e| anyhow!("{e}"))?;
        eval.await.map_err(|e| anyhow!("{e}"))?;

        let value = runtime
            .execute_script("hurl:result", "globalThis.__hurlResult ?? null")
            .map_err(|e| anyhow!("{e}"))?;
        deno_core::scope!(scope, runtime);
        let local = deno_core::v8::Local::new(scope, value);
        if local.is_null_or_undefined() {
            bail!("{} did not finish", display_name(root, script));
        }
        let text = local.to_rust_string_lossy(scope);
        serde_json::from_str(&text).context("reading the hook result")
    }
}

/// What a hook that failed had logged and tested.
#[cfg(feature = "v8")]
fn partial_output(runtime: &mut JsRuntime) -> Option<HookOutput> {
    let value = runtime
        .execute_script("hurl:partial", "globalThis.__hurlPartial?.() ?? null")
        .ok()?;
    deno_core::scope!(scope, runtime);
    let local = deno_core::v8::Local::new(scope, value);
    if local.is_null_or_undefined() {
        return None;
    }
    serde_json::from_str(&local.to_rust_string_lossy(scope)).ok()
}

fn display_name(root: &Path, script: &Path) -> String {
    script
        .strip_prefix(root)
        .unwrap_or(script)
        .display()
        .to_string()
}

/// `canonicalize` without Windows' `\\?\` verbatim prefix, which breaks `file:` URLs and
/// prefix checks against paths that lack it.
trait Canonical {
    fn canonical(&self) -> std::io::Result<PathBuf>;
}

impl<P: AsRef<Path>> Canonical for P {
    fn canonical(&self) -> std::io::Result<PathBuf> {
        dunce::canonicalize(self)
    }
}

/// Whether this build can run hooks (the `v8` feature). Builds for platforms without a
/// prebuilt V8 leave it out; hooks then fail with a clear error.
pub const ENGINE_AVAILABLE: bool = cfg!(feature = "v8");

/// Starts the names, in [`HookInput::secrets`], of values that no name stands for any more
/// but that stay redacted. Hooks don't see them in `secrets.names()`.
pub const FORMER_SECRET: &str = "__redacted_";

/// Replaces secret values in console output and test messages with `***`.
#[cfg_attr(not(feature = "v8"), allow(dead_code))]
fn redact(output: &mut HookOutput, secrets: &BTreeMap<String, String>) {
    let values: Vec<&str> = secrets
        .values()
        .map(String::as_str)
        .filter(|v| !v.is_empty())
        .collect();
    if values.is_empty() {
        return;
    }
    let mask = |s: &mut String| {
        for v in &values {
            if s.contains(v) {
                *s = s.replace(v, "***");
            }
        }
    };
    output.logs.iter_mut().for_each(|l| mask(&mut l.message));
    output
        .tests
        .iter_mut()
        .filter_map(|t| t.message.as_mut())
        .for_each(mask);
}

/// Loads modules only from the scripts folder.
#[cfg(feature = "v8")]
struct SandboxLoader {
    root: PathBuf,
    /// The hook file, when it is a plain script, and its wrapped code.
    plain: Option<(ModuleSpecifier, String)>,
}

#[cfg(feature = "v8")]
impl ModuleLoader for SandboxLoader {
    fn resolve(
        &self,
        specifier: &str,
        referrer: &str,
        kind: ResolutionKind,
    ) -> ModuleResolveResponse {
        let bare = !(specifier.starts_with("./")
            || specifier.starts_with("../")
            || specifier.starts_with('/')
            || specifier.contains(':'));
        if bare {
            // `import x from "lodash"`: there are no packages, only files.
            return Err(ModuleLoaderError::generic(format!(
                "can't import \"{specifier}\": hook scripts can import other files in \
                 .hurl/scripts (\"./{specifier}.js\"), not npm packages. Hashing, HMAC, \
                 UUIDs and base64 are built in (hurl.hash, hurl.hmac, crypto, btoa)"
            )));
        }
        let url = resolve_import(specifier, referrer)
            .map_err(|e| ModuleLoaderError::generic(e.to_string()))?;
        let allowed = url.scheme() == "file"
            && url
                .to_file_path()
                .ok()
                .map(|p| normalize(&p).starts_with(&self.root))
                .unwrap_or(false);
        if !allowed {
            return Err(ModuleLoaderError::generic(format!(
                "{specifier} is outside .hurl/scripts; hooks can only import other scripts there"
            )));
        }
        let _ = kind;
        Ok(url)
    }

    fn load(
        &self,
        specifier: &ModuleSpecifier,
        referrer: Option<&ModuleLoadReferrer>,
        options: ModuleLoadOptions,
    ) -> ModuleLoadResponse {
        if let Some((url, code)) = &self.plain {
            if url == specifier {
                return ModuleLoadResponse::Sync(Ok(ModuleSource::new(
                    ModuleType::JavaScript,
                    ModuleSourceCode::String(code.clone().into()),
                    specifier,
                    None,
                )));
            }
        }
        FsModuleLoader.load(specifier, referrer, options)
    }
}

/// Resolves `.` and `..` without touching the file system (the file may not exist yet).
#[cfg(feature = "v8")]
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            std::path::Component::ParentDir => {
                out.pop();
            }
            std::path::Component::CurDir => {}
            other => out.push(other.as_os_str()),
        }
    }
    out.canonical().unwrap_or(out)
}

/// Tells an attached debugger that the hook has finished and keeps its session served
/// until it disconnects (or briefly, if it does not), so replies already queued, such
/// as the answer to its last resume, reach it before the socket closes.
#[cfg(feature = "v8")]
fn linger_for_debugger(runtime: &JsRuntime) {
    const LINGER: Duration = Duration::from_secs(2);
    let inspector = runtime.inspector();
    inspector.broadcast_context_destroyed();
    let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
    let deadline = std::time::Instant::now() + LINGER;
    while inspector.sessions_state().has_active && std::time::Instant::now() < deadline {
        inspector.poll_sessions_from_event_loop(&mut cx);
        std::thread::sleep(Duration::from_millis(5));
    }
}
