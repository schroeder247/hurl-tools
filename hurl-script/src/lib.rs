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
use anyhow::anyhow;
use anyhow::{bail, Context, Result};
#[cfg(feature = "v8")]
use deno_core::error::ModuleLoaderError;
#[cfg(feature = "v8")]
use deno_core::{
    resolve_import, FsModuleLoader, JsRuntime, ModuleLoadOptions, ModuleLoadReferrer,
    ModuleLoadResponse, ModuleLoader, ModuleResolveResponse, ModuleSpecifier, PollEventLoopOptions,
    ResolutionKind, RuntimeOptions,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;

#[cfg(all(feature = "v8", target_os = "linux", target_env = "gnu"))]
mod glibc_compat;
#[cfg(feature = "v8")]
mod inspector;

#[cfg(feature = "v8")]
const PRELUDE: &str = include_str!("js/prelude.js");

/// Default limit for one hook call.
pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(5);

/// When a hook runs relative to its request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Phase {
    Before,
    After,
}

impl Phase {
    pub fn as_str(self) -> &'static str {
        match self {
            Phase::Before => "before",
            Phase::After => "after",
        }
    }
}

/// The request a hook belongs to, as written in the `.hurl` file.
#[derive(Debug, Clone, Default, Serialize)]
pub struct RequestInfo {
    pub file: String,
    /// 1-based entry index.
    pub index: u32,
    /// 1-based line of the request.
    pub line: u32,
    pub method: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize)]
pub struct Header {
    pub name: String,
    pub value: String,
}

/// The response an `after` hook sees.
#[derive(Debug, Clone, Serialize)]
pub struct ResponseInfo {
    pub status: u16,
    pub headers: Vec<Header>,
    /// The body as text; `None` for binary bodies.
    pub body: Option<String>,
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
    /// Captures of the request, by name.
    pub captures: BTreeMap<String, Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub response: Option<ResponseInfo>,
    /// True when the data comes from an earlier run's cache rather than this run.
    #[serde(rename = "fromCache")]
    pub from_cache: bool,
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
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct TestOutcome {
    pub name: String,
    pub passed: bool,
    #[serde(default)]
    pub message: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct LogLine {
    pub level: String,
    pub message: String,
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
}

impl HookOutput {
    pub fn failed_tests(&self) -> impl Iterator<Item = &TestOutcome> {
        self.tests.iter().filter(|t| !t.passed)
    }
}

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
    timeout: Duration,
    debugging: Option<Debugging>,
}

impl ScriptHost {
    /// `scripts_dir` is usually `<project>/.hurl/scripts`; hooks and their imports must live in it.
    pub fn new(scripts_dir: impl Into<PathBuf>) -> Self {
        Self {
            scripts_dir: scripts_dir.into(),
            timeout: DEFAULT_TIMEOUT,
            debugging: None,
        }
    }

    /// Offers each hook call to a JavaScript debugger (see [`Debugging`]).
    pub fn with_debugging(mut self, debugging: Debugging) -> Self {
        self.debugging = Some(debugging);
        self
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout;
        self
    }

    pub fn scripts_dir(&self) -> &Path {
        &self.scripts_dir
    }

    /// Resolves a script named in a `.hurl` file or settings (`auth.js`, `scripts/auth.js`
    /// or an absolute path) to a file inside the scripts folder.
    pub fn resolve_script(&self, name: &str) -> Result<PathBuf> {
        let root = self
            .scripts_dir
            .canonical()
            .with_context(|| format!("scripts folder {} not found", self.scripts_dir.display()))?;
        let trimmed = name.trim().trim_start_matches("./");
        let candidates = [
            PathBuf::from(trimmed),
            self.scripts_dir.join(trimmed),
            self.scripts_dir
                .join(trimmed.strip_prefix("scripts/").unwrap_or(trimmed)),
        ];
        for c in candidates {
            if let Ok(p) = c.canonical() {
                if p.starts_with(&root) && p.is_file() {
                    return Ok(p);
                }
            }
        }
        bail!("script {name} not found in {}", self.scripts_dir.display())
    }

    /// Runs the `phase` function exported by `script` with `input`.
    pub fn run(&self, script: &Path, input: &HookInput) -> Result<HookOutput> {
        let script = self.resolve_script(&script.to_string_lossy())?;
        let root = self.scripts_dir.canonical()?;
        #[cfg(feature = "v8")]
        {
            let rt = tokio::runtime::Builder::new_current_thread()
                .enable_all()
                .build()
                .context("starting the script runtime")?;
            let mut output = rt.block_on(self.run_async(&root, &script, input))?;
            redact(&mut output, &input.secrets);
            Ok(output)
        }
        #[cfg(not(feature = "v8"))]
        {
            let _ = input;
            bail!(
                "cannot run {}: this build of hurl-tools has no JavaScript engine",
                display_name(&root, &script)
            )
        }
    }

    #[cfg(feature = "v8")]
    async fn run_async(&self, root: &Path, script: &Path, input: &HookInput) -> Result<HookOutput> {
        let mut runtime = JsRuntime::new(RuntimeOptions {
            module_loader: Some(Rc::new(SandboxLoader {
                root: root.to_path_buf(),
            })),
            inspector: self.debugging.is_some(),
            is_main: true,
            ..Default::default()
        });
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
        let timeout = if attached {
            Duration::from_secs(60 * 60 * 24)
        } else {
            self.timeout
        };
        let watchdog = std::thread::spawn(move || {
            if done_rx.recv_timeout(timeout).is_err() {
                handle.terminate_execution();
                return true;
            }
            false
        });

        let result = self.evaluate(&mut runtime, root, script, input).await;
        let _ = done_tx.send(());
        let timed_out = watchdog.join().unwrap_or(false);
        if timed_out {
            bail!(
                "{} timed out after {} ms",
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
}

#[cfg(feature = "v8")]
impl ModuleLoader for SandboxLoader {
    fn resolve(
        &self,
        specifier: &str,
        referrer: &str,
        kind: ResolutionKind,
    ) -> ModuleResolveResponse {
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
