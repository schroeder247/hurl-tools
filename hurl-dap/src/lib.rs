//! Hurl Debug Adapter Protocol (DAP) Server
//!
//! Provides debugging capabilities for Hurl HTTP testing files:
//! - Step through HTTP requests one at a time, or into one: its hooks, the final request
//!   before it is sent, the response, each capture and assert, filter by filter
//! - Inspect variables and captured values
//! - View request/response details at each step
//! - Set breakpoints on specific entries
//! - Expandable JSON response body in Variables pane
//! - JSONPath evaluation in Watch expressions
//!
//! # Variables Pane
//!
//! The Variables pane shows, besides those of a request that is stepped into:
//! - **Captured Variables**: Values captured by `[Captures]` sections
//! - **Response**: Status code and headers from the last HTTP response
//! - **Response Body**: Expandable JSON tree of the response body
//!
//! # Watch Expressions
//!
//! Watch expressions support:
//! - JSONPath queries starting with `$` (e.g., `$.data.users[0].name`)
//! - Captured variable names (e.g., `token`)
//! - Hurl queries with filters (e.g., `jsonpath "$.items" count`)
//!
//! The Debug Console also sends requests, sets variables and runs JavaScript.
//!
//! # Performance
//!
//! Optimized for responsiveness with:
//! - jemalloc allocator for reduced fragmentation
//! - Pre-serialized static JSON responses for capabilities
//! - `&'static str` for event names to avoid allocations
//! - Larger I/O buffers (64KB) for reduced syscalls
//! - Single write calls for complete messages
//! - SmallVec for breakpoints and entries (typically <16 items)
//! - Fast path HTTP method detection via first-byte check

mod console;
mod inside;
mod save;

use anyhow::{Context, Result};
use hurl_embedded::inspect::{self, ResponseData, SECRET_MASK};
use hurl_runner::hooks::{self, EntryHooks, EntryRunner, ScriptedRun, ScriptsConfig};
use jsonpath_rust::JsonPath;
use once_cell::sync::Lazy;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use smallvec::SmallVec;
use std::collections::BTreeMap;
use std::collections::HashMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicI64, Ordering};
use std::sync::{mpsc, Arc, Mutex};

// ============================================================================
// Constants and Pre-computed Data
// ============================================================================

/// Buffer size for I/O operations (64KB for fewer syscalls).
const IO_BUFFER_SIZE: usize = 65536;

/// Initial capacity for message buffer.
const MSG_BUFFER_CAPACITY: usize = 4096;

/// HTTP methods recognized for entry detection.
const HTTP_METHODS: &[&str] = &[
    "GET", "POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS", "CONNECT", "TRACE",
];

/// Environment file patterns to discover relative to workspace root.
const ENV_PATTERNS: &[&str] = &[".hurl/.env", ".hurl/.env.local"];

/// Config file name relative to workspace root.
const CONFIG_FILE: &str = ".hurl/settings.json";

/// Pre-serialized capabilities response body.
///
/// Computed once at startup to avoid repeated JSON serialization.
static CAPABILITIES_JSON: Lazy<Value> = Lazy::new(|| {
    serde_json::json!({
        "supportsConfigurationDoneRequest": true,
        "supportsFunctionBreakpoints": false,
        "supportsConditionalBreakpoints": true,
        "supportsEvaluateForHovers": true,
        "supportsStepBack": false,
        "supportsSetVariable": true,
        "supportsRestartFrame": false,
        "supportsGotoTargetsRequest": false,
        "supportsStepInTargetsRequest": false,
        "supportsCompletionsRequest": true,
        "supportsModulesRequest": false,
        "supportsExceptionOptions": false,
        "supportsValueFormattingOptions": false,
        "supportsExceptionInfoRequest": true,
        "supportTerminateDebuggee": true,
        "supportsDelayedStackTraceLoading": false,
        "supportsLoadedSourcesRequest": false,
        "supportsTerminateThreadsRequest": false,
        "supportsSetExpression": false,
        "supportsTerminateRequest": true
    })
});

/// Pre-built threads response body.
static THREADS_JSON: Lazy<Value> = Lazy::new(|| {
    serde_json::json!({
        "threads": [{
            "id": 1,
            "name": "Hurl Execution"
        }]
    })
});

// ============================================================================
// DAP Protocol Types
// ============================================================================

static EVENT_SEQ: AtomicI64 = AtomicI64::new(1000);

/// Returns the next sequence number for events.
#[inline]
fn next_event_seq() -> i64 {
    EVENT_SEQ.fetch_add(1, Ordering::SeqCst)
}

#[derive(Debug, Deserialize)]
struct Request {
    seq: i64,
    /// "request", or "response" for answers to our own requests (startDebugging).
    #[serde(rename = "type", default)]
    msg_type: String,
    #[serde(default)]
    command: String,
    arguments: Option<Value>,
}

#[derive(Debug, Serialize)]
struct Response {
    seq: i64,
    #[serde(rename = "type")]
    msg_type: &'static str,
    request_seq: i64,
    success: bool,
    /// The request's command. The protocol requires it: VS Code relies on it to map
    /// source paths in responses (stackTrace, setBreakpoints, ...) to the remote machine
    /// under Remote SSH, WSL, containers and Codespaces. Without it the editor opens
    /// the path on the local machine and fails.
    command: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<Value>,
}

impl Response {
    /// Creates a successful response with optional body.
    fn success(request_seq: i64, body: Option<Value>) -> Self {
        Self {
            seq: next_event_seq(),
            msg_type: "response",
            request_seq,
            success: true,
            command: String::new(),
            message: None,
            body,
        }
    }

    /// Creates an error response with message.
    fn error(request_seq: i64, message: String) -> Self {
        Self {
            seq: next_event_seq(),
            msg_type: "response",
            request_seq,
            success: false,
            command: String::new(),
            message: Some(message),
            body: None,
        }
    }
}

/// DAP event message.
///
/// Uses `&'static str` for event name to avoid allocation.
#[derive(Debug, Serialize)]
struct Event {
    seq: i64,
    #[serde(rename = "type")]
    msg_type: &'static str,
    event: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    body: Option<Value>,
}

impl Event {
    /// Creates a new event with the given name and optional body.
    fn new(event: &'static str, body: Option<Value>) -> Self {
        Self {
            seq: next_event_seq(),
            msg_type: "event",
            event,
            body,
        }
    }

    /// Creates a "stopped" event.
    fn stopped(reason: &'static str, thread_id: i64) -> Self {
        Self::new(
            "stopped",
            Some(serde_json::json!({
                "reason": reason,
                "threadId": thread_id
            })),
        )
    }

    /// A "stopped" event on an exception, with the text editors show for it.
    fn stopped_on_error(description: String, thread_id: i64) -> Self {
        Self::new(
            "stopped",
            Some(serde_json::json!({
                "reason": "exception",
                "description": description,
                "text": description,
                "threadId": thread_id
            })),
        )
    }

    /// Creates an "output" event for the Debug Console.
    fn output(category: &'static str, text: String) -> Self {
        Self::new(
            "output",
            Some(serde_json::json!({
                "category": category,
                "output": text
            })),
        )
    }

    /// Has the client read the values of its panes again.
    fn invalidated() -> Self {
        Self::new(
            "invalidated",
            Some(serde_json::json!({ "areas": ["variables"] })),
        )
    }

    /// Creates a "terminated" event.
    fn terminated() -> Self {
        Self::new("terminated", None)
    }

    /// Creates an "initialized" event.
    fn initialized() -> Self {
        Self::new("initialized", None)
    }
}

// ============================================================================
// Debug Session State
// ============================================================================

/// Starting reference ID for dynamic JSON tree expansion.
/// Those below are the scopes and their fixed children.
const JSON_VAR_REF_START: i64 = 100;

/// Reference ID of the Project Variables scope.
const PROJECT_VAR_REF: i64 = 5;

/// Scopes of a request that is stepped into, and what they expand to.
const EVALUATION_REF: i64 = 6;
const REQUEST_REF: i64 = 7;
const WIRE_REF: i64 = 8;
const USED_REF: i64 = 9;
const HEADERS_REF: i64 = 10;
const QUERY_REF: i64 = 11;
const FORM_REF: i64 = 12;
const COOKIES_REF: i64 = 13;
const SENT_REF: i64 = 14;
const JAR_REF: i64 = 15;

const NO_RESPONSE: &str = "No response yet: step over a request first";

const EVALUATE_HELP: &str =
    "Use a variable (host or {{host}}), status, JSONPath for the response body ($.data.name), or a Hurl query (header \"Location\").";

/// The key a source file's breakpoints are kept under: its canonical path, so the
/// program and a breakpoint's source match however each was spelled.
fn source_key(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Debug session state.
///
/// Note: DAP is single-threaded so we use direct ownership instead of Arc<Mutex>.
struct HurlDebugSession {
    file_path: Option<PathBuf>,
    content: String,
    /// Entry line numbers stored in SmallVec to avoid heap allocation for typical files.
    entries: SmallVec<[u32; 16]>,
    current_entry: usize,
    /// The first and last line (1-based) of what each request checks in its response.
    response_lines: Vec<Option<(u32, u32)>>,
    /// Breakpoints by source file. VS Code sends every source's
    /// breakpoints to every debug adapter, a hook script's included, so only the
    /// program's own count.
    breakpoints: HashMap<PathBuf, Vec<inside::Breakpoint>>,
    /// Launch option `stopOnEntry` (default false): pause before the first request.
    stop_on_entry: bool,
    /// Launch option `stopAtLine` (1-based): pause once before the request containing it.
    stop_at_line: Option<u32>,
    variables: HashMap<String, String>,
    last_response: Option<ResponseInfo>,
    launched: bool,
    terminated: bool,
    /// A request failed (Hurl stops the file there): the session is paused on it so
    /// its error and response can be read, and the next step or continue ends it.
    failed: bool,
    /// Hurl's error text for the request that failed, for exceptionInfo.
    last_error: String,
    /// One line on why the session paused on its last request.
    stop_reason: String,
    /// Dynamic variable reference counter for nested JSON expansion.
    next_var_ref: i64,
    /// Maps variable reference IDs to JSON paths for expansion.
    var_ref_paths: HashMap<i64, VarRef>,
    /// Discovered .env files and variable files from settings.json.
    env_files: SmallVec<[PathBuf; 4]>,
    /// Inline variables from settings.json, profile, and launch config.
    inline_variables: HashMap<String, String>,
    /// Project root (holds `.hurl/`).
    root: PathBuf,
    profile: Option<String>,
    /// Hooks from settings.json `scripts`.
    scripts: ScriptsConfig,
    /// Requests and their hooks, when the file parses.
    entry_hooks: Option<Vec<EntryHooks>>,
    /// Runs requests one at a time, carrying captures, cookies and hook variables.
    runner: Option<EntryRunner>,
    /// The client can start child debug sessions (startDebugging), for hook breakpoints.
    client_starts_debugging: bool,
    /// Launch option `debugScripts` (default true): let a JavaScript debugger attach to hooks.
    debug_scripts: bool,
    /// Launch option `scriptDebugging: "event"`: announce hooks with a `hurlScriptDebug`
    /// event for the client to attach a JavaScript debugger itself (VS Code starts child
    /// sessions with the parent's adapter type, so `startDebugging` cannot name js-debug).
    script_debug_events: bool,
    /// Launch option `insecure`: don't verify TLS certificates.
    insecure: bool,
    /// Options, secrets and cookies from settings and the profile, read on first use.
    settings: Option<hurl_runner::SessionSettings>,
    /// What the thread that reads the client's messages shares with this one.
    control: Arc<Control>,
    /// The request that is paused inside.
    flight: Option<inside::Flight>,
    /// What was seen of the request that ran last, or is running.
    followed: inside::Followed,
    /// The responses that queries look at: one, or more after redirects.
    responses: Vec<ResponseData>,
    /// What hooks of the current request logged that is shown already.
    logged: Vec<(String, String, String)>,
    /// Where values that captures, hooks and the debugger set came from.
    origins: HashMap<String, String>,
    /// The run's state, for requests typed in the Debug Console.
    scratch: Option<hooks::Scratch>,
    /// What the Debug Console did last, for `save`.
    tried: Option<save::Tried>,
    /// The request typed in the Debug Console last, until it is saved to the file.
    console_request: Option<String>,
    /// Which request the responses are of.
    about: save::About,
    /// Requests saved to the file from the Debug Console: they ran already.
    skip: Vec<usize>,
    /// The client reads values again on the `invalidated` event.
    client_invalidates: bool,
}

/// What a variable reference expands to.
#[derive(Debug, Clone)]
enum VarRef {
    /// The value at a JSONPath of the response body.
    Path(String),
    /// The values at these JSONPaths: an expression with several matches.
    Matches(Vec<String>),
    /// A value of its own, such as what a filter gave.
    Value(Value),
    /// Names and texts.
    Fields(Vec<(String, String)>),
    /// Variables that are made already.
    Listed(Vec<Value>),
}

/// Shared with the thread that reads the client's messages, so Stop, Restart and Pause work
/// while requests run or a hook is paused in the JavaScript debugger.
#[derive(Debug, Default)]
struct Control {
    /// Commands that run requests, read but not finished.
    running: AtomicI64,
    /// Pause before the next request.
    pause: AtomicBool,
    /// The session's report folder, removed when the adapter exits.
    report_dir: Mutex<Option<PathBuf>>,
}

impl Control {
    fn remove_report_dir(&self) {
        let dir = self.report_dir.lock().ok().and_then(|mut d| d.take());
        if let Some(dir) = dir {
            let _ = fs::remove_dir_all(dir);
        }
    }
}

/// Whether a message runs requests (or a script), which can take as long as the server (or someone
/// stepping through a hook) does.
fn runs_requests(request: &Request) -> bool {
    match request.command.as_str() {
        "configurationDone" | "continue" | "next" | "stepIn" | "stepOut" => true,
        "evaluate" => {
            let text = |key: &str| {
                let args = request.arguments.as_ref();
                args.and_then(|a| a.get(key)).and_then(Value::as_str)
            };
            text("context") == Some("repl") && text("expression").is_some_and(console::runs)
        }
        _ => false,
    }
}

#[derive(Debug, Clone)]
struct ResponseInfo {
    status: u16,
    headers: Vec<(String, String)>,
    body: String,
    /// Parsed JSON body for tree expansion
    body_json: Option<Value>,
}

/// `value` with each of `secrets` in its text as dots.
fn masked(value: &Value, secrets: &[String]) -> Value {
    match value {
        Value::String(s) => Value::String(hurl_embedded::inspect::mask(s, secrets)),
        Value::Array(items) => items.iter().map(|v| masked(v, secrets)).collect(),
        Value::Object(items) => Value::Object(
            items
                .iter()
                .map(|(k, v)| (k.clone(), masked(v, secrets)))
                .collect(),
        ),
        other => other.clone(),
    }
}

impl HurlDebugSession {
    fn new() -> Self {
        Self {
            file_path: None,
            content: String::new(),
            entries: SmallVec::new(),
            current_entry: 0,
            breakpoints: HashMap::new(),
            stop_on_entry: false,
            stop_at_line: None,
            variables: HashMap::new(),
            last_response: None,
            launched: false,
            terminated: false,
            failed: false,
            last_error: String::new(),
            stop_reason: String::new(),
            next_var_ref: JSON_VAR_REF_START,
            var_ref_paths: HashMap::new(),
            env_files: SmallVec::new(),
            inline_variables: HashMap::new(),
            root: PathBuf::new(),
            profile: None,
            scripts: ScriptsConfig::default(),
            entry_hooks: None,
            runner: None,
            client_starts_debugging: false,
            debug_scripts: true,
            script_debug_events: false,
            insecure: false,
            settings: None,
            control: Arc::default(),
            response_lines: Vec::new(),
            flight: None,
            followed: inside::Followed::default(),
            responses: Vec::new(),
            origins: HashMap::new(),
            logged: Vec::new(),
            scratch: None,
            tried: None,
            console_request: None,
            about: save::About::Console,
            skip: Vec::new(),
            client_invalidates: false,
        }
    }

    /// Forgets what the references handed out so far expand to. Numbers aren't used again,
    /// so an old one never shows something else.
    fn reset_var_refs(&mut self) {
        self.var_ref_paths.clear();
    }

    /// Allocates a new variable reference ID.
    fn alloc_var_ref(&mut self, target: VarRef) -> i64 {
        let ref_id = self.next_var_ref;
        self.next_var_ref += 1;
        self.var_ref_paths.insert(ref_id, target);
        ref_id
    }

    /// Parses a Hurl file and extracts entry line numbers.
    ///
    /// # Performance
    ///
    /// Uses fast path HTTP method detection via first-byte check.
    fn parse_file(&mut self, path: &PathBuf) -> Result<()> {
        self.content = fs::read_to_string(path)
            .with_context(|| format!("Failed to read file: {}", path.display()))?;
        self.file_path = Some(path.clone());
        self.entries.clear();

        // Entries are stored with 0-indexed line numbers; converted to 1-indexed for DAP protocol in current_line()
        for (line_num, line) in self.content.lines().enumerate() {
            let trimmed = line.trim();
            if is_http_method_line(trimmed) {
                self.entries.push(line_num as u32);
            }
        }

        tracing::debug!(
            "Parsed {} entries from {}",
            self.entries.len(),
            path.display()
        );
        Ok(())
    }

    /// Discovers workspace .env files and loads settings.json variables.
    ///
    /// Looks for `.hurl/` directory relative to the hurl file's parent or
    /// a provided workspace root. Discovers:
    /// - `.hurl/.env`, `.hurl/.env.local`, `.hurl/.env.<HURL_ENV>`
    /// - `.hurl/.env.cache`, or `.hurl/.env.cache.<profile>` with a profile
    /// - Variable files from `settings.json` `variables.files`
    /// - Inline variables from `settings.json` `variables.inline`
    /// - Profile variables if a profile name is provided
    /// - Launch config variables (highest priority)
    fn load_workspace_variables(
        &mut self,
        workspace_root: Option<&str>,
        profile: Option<&str>,
        launch_variables: Option<&serde_json::Map<String, Value>>,
        launch_env_file: Option<&Path>,
    ) {
        // Determine workspace root: explicit cwd > file parent > current dir
        let root = if let Some(ws) = workspace_root {
            PathBuf::from(ws)
        } else if let Some(ref fp) = self.file_path {
            // The nearest folder with a .hurl/ project, else the file's folder.
            let parent = fp.parent().unwrap_or_else(|| std::path::Path::new("."));
            parent
                .ancestors()
                .find(|d| hurl_runner::is_project_dir(d))
                .unwrap_or(parent)
                .to_path_buf()
        } else {
            std::env::current_dir().unwrap_or_default()
        };

        tracing::debug!("Workspace root for variables: {}", root.display());
        self.root = root.clone();
        self.profile = profile.map(str::to_string);
        self.scripts = ScriptsConfig::default();
        self.drop_flight();
        self.scratch = None;
        self.runner = None;
        self.settings = None;

        self.env_files.clear();
        self.inline_variables.clear();

        // The workspace levels from the outermost down to this project, as in the runner.
        let lv = hurl_runner::levels::levels(&root);
        let hurl_env = std::env::var("HURL_ENV").ok();
        let mut origins = HashMap::new();

        // 1. Discover standard .env files
        if lv.is_empty() {
            for pattern in ENV_PATTERNS {
                let path = root.join(pattern);
                if path.exists() {
                    tracing::debug!("Found env file: {}", path.display());
                    self.env_files.push(path);
                }
            }

            // Check for HURL_ENV-specific file
            if let Some(env) = &hurl_env {
                let env_specific = root.join(format!(".hurl/.env.{}", env));
                if env_specific.exists() {
                    tracing::debug!("Found env-specific file: {}", env_specific.display());
                    self.env_files.push(env_specific);
                }
            }
        } else {
            self.env_files
                .extend(hurl_runner::levels::env_files(&lv, hurl_env.as_deref()));
        }

        // 2. Load settings.json if it exists: every level's, merged, the nearest winning.
        let config_path = root.join(CONFIG_FILE);
        let settings = if lv.iter().any(|l| l.settings_path().is_file()) {
            let (merged, from) = hurl_runner::levels::merged_settings(&lv);
            origins = from.into_iter().collect();
            Some(merged)
        } else if config_path.exists() {
            tracing::debug!("Loading settings from: {}", config_path.display());
            fs::read_to_string(&config_path)
                .ok()
                .and_then(|content| hurl_runner::jsonc::parse(&content).ok())
        } else {
            None
        };
        {
            {
                if let Some(settings) = settings {
                    if let Some(scripts) = settings.get("scripts") {
                        match serde_json::from_value::<ScriptsConfig>(scripts.clone()) {
                            Ok(cfg) => self.scripts = cfg,
                            Err(e) => tracing::warn!("Warning: invalid scripts settings: {e}"),
                        }
                    }
                    // Extract variables.files
                    if let Some(files) = settings
                        .get("variables")
                        .and_then(|v| v.get("files"))
                        .and_then(|f| f.as_array())
                    {
                        for file_val in files {
                            if let Some(file_str) = file_val.as_str() {
                                let file_path = root.join(file_str);
                                if file_path.exists() && !self.env_files.contains(&file_path) {
                                    tracing::debug!(
                                        "Found settings variable file: {}",
                                        file_path.display()
                                    );
                                    self.env_files.push(file_path);
                                }
                            }
                        }
                    }

                    // Extract variables.inline
                    if let Some(inline) = settings
                        .get("variables")
                        .and_then(|v| v.get("inline"))
                        .and_then(|i| i.as_object())
                    {
                        for (key, val) in inline {
                            let val_str = match val {
                                Value::String(s) => s.clone(),
                                Value::Number(n) => n.to_string(),
                                Value::Bool(b) => b.to_string(),
                                _ => continue,
                            };
                            self.inline_variables.insert(key.clone(), val_str);
                        }
                    }
                    // A project's own .env wins over the workspace's settings.
                    let env_files: Vec<PathBuf> = self.env_files.iter().cloned().collect();
                    for name in hurl_runner::levels::shadowed_inline(&origins, &env_files) {
                        self.inline_variables.remove(&name);
                    }

                    // Apply profile if specified
                    if let Some(profile_name) = profile {
                        if let Some(profile_cfg) =
                            settings.get("profiles").and_then(|p| p.get(profile_name))
                        {
                            tracing::debug!("Applying profile: {}", profile_name);
                            if let Some(vars) =
                                profile_cfg.get("variables").and_then(|v| v.as_object())
                            {
                                for (key, val) in vars {
                                    let val_str = match val {
                                        Value::String(s) => s.clone(),
                                        Value::Number(n) => n.to_string(),
                                        Value::Bool(b) => b.to_string(),
                                        _ => continue,
                                    };
                                    self.inline_variables.insert(key.clone(), val_str);
                                }
                            }
                        } else {
                            tracing::warn!("profile '{}' not found in settings.json", profile_name);
                        }
                    }
                }
            }
        }

        // 3. What earlier runs with this profile captured (after settings files, before
        // inline vars)
        let cache_path = hurl_script::profile_files::capture_file(&root, profile);
        if cache_path.exists() && !self.env_files.contains(&cache_path) {
            tracing::debug!("Found env cache: {}", cache_path.display());
            self.env_files.push(cache_path);
        }

        // The launch configuration's own file wins over the project's.
        if let Some(file) = launch_env_file {
            self.env_files.push(file.to_path_buf());
        }

        // 4. Apply launch config variables (highest priority, overrides everything)
        if let Some(vars) = launch_variables {
            for (key, val) in vars {
                let val_str = match val {
                    Value::String(s) => s.clone(),
                    Value::Number(n) => n.to_string(),
                    Value::Bool(b) => b.to_string(),
                    _ => continue,
                };
                self.inline_variables.insert(key.clone(), val_str);
            }
        }

        tracing::debug!(
            "Loaded {} env files, {} inline variables",
            self.env_files.len(),
            self.inline_variables.len()
        );

        // Requests from Hurl's own parser, with their hooks. A file that does not parse
        // keeps the line scan from parse_file, and Hurl reports the error when it runs.
        self.entry_hooks = hooks::entry_hooks(&self.content, &self.scripts);
        if let Some(ref entries) = self.entry_hooks {
            self.entries = entries.iter().map(|e| e.line.saturating_sub(1)).collect();
        }
        self.response_lines = hooks::response_lines(&self.content);
    }

    /// The session's private report folder, created on first use (responses can hold tokens).
    fn report_dir(&mut self) -> Result<PathBuf> {
        let mut shared = self
            .control
            .report_dir
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if let Some(dir) = shared.as_ref() {
            return Ok(dir.clone());
        }
        let dir = std::env::temp_dir().join(format!(
            "hurl-dap-{}-{}",
            std::process::id(),
            next_event_seq()
        ));
        let mut builder = fs::DirBuilder::new();
        builder.recursive(true);
        #[cfg(unix)]
        std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
        builder
            .create(&dir)
            .context("Failed to create report directory")?;
        *shared = Some(dir.clone());
        Ok(dir)
    }

    /// Settings and profile options a run of this file uses, read on first use.
    fn settings(&mut self) -> Result<&hurl_runner::SessionSettings> {
        if self.settings.is_none() {
            let scratch = self.report_dir()?;
            // Settings are read from the project folder, which becomes the current one.
            let cwd = std::env::current_dir().unwrap_or_default();
            self.root = cwd.join(&self.root);
            self.file_path = self.file_path.take().map(|f| cwd.join(f));
            for f in &mut self.env_files {
                *f = cwd.join(&*f);
            }
            self.settings = Some(hurl_runner::session_settings(
                &self.root,
                self.profile.as_deref(),
                self.insecure,
                &scratch,
            )?);
        }
        Ok(self.settings.as_ref().expect("settings were just read"))
    }

    /// Variables the file starts with, lowest precedence first: the environment, `.env`
    /// files, then settings, the profile and the launch configuration.
    fn project_variables(&self) -> BTreeMap<String, Value> {
        let mut vars = hooks::env_variables();
        vars.extend(hooks::read_dotenv_files(&self.env_files));
        vars.extend(
            self.inline_variables
                .iter()
                .map(|(k, v)| (k.clone(), Value::String(v.clone()))),
        );
        vars
    }

    /// What `{{name}}` stands for in the next request: a value a capture or hook set, else
    /// the project's. Secrets show as dots.
    fn variable(&mut self, name: &str) -> Option<String> {
        if let Some(v) = self.variables.get(name) {
            return Some(v.clone());
        }
        if self.is_secret(name) {
            return Some(SECRET_MASK.to_string());
        }
        self.project_variables().get(name).map(plain_text)
    }

    fn is_secret(&mut self, name: &str) -> bool {
        if self.captured_secret(name) {
            return true;
        }
        self.settings().is_ok_and(|s| {
            s.secrets.contains_key(name) || s.secrets_file_names.iter().any(|n| n == name)
        })
    }

    /// Whether `name` is a capture marked `redact`.
    fn captured_secret(&self, name: &str) -> bool {
        self.scratch.as_ref().is_some_and(|s| {
            s.secrets()
                .get(name)
                .is_some_and(|v| s.vars.get(name).and_then(Value::as_str) == Some(v))
        })
    }

    /// `value` as it shows: dots in place of secrets.
    pub(crate) fn shown(&self, value: &Value) -> Value {
        let secrets = match (&self.runner, &self.scratch) {
            (Some(r), _) => r.secrets(),
            (None, Some(s)) => s.secrets(),
            _ => return value.clone(),
        };
        let mut secrets: Vec<String> = secrets.values().cloned().collect();
        secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
        masked(value, &secrets)
    }

    /// Builds the request runner on first use.
    fn runner(&mut self) -> Result<&mut EntryRunner> {
        if self.runner.is_none() {
            let shown = self.file_path.clone().context("No file loaded")?;
            let entries = match self.entry_hooks.clone() {
                Some(e) => e,
                None => anyhow::bail!(
                    "{} does not parse: {}",
                    shown.display(),
                    hooks::parse_error(&self.content).unwrap_or_else(|| "unknown error".into())
                ),
            };
            let settings = self.settings()?;
            let mut base_args = settings.args.clone();
            let mut secrets = settings.secrets.clone();
            let http = settings.http.clone();
            let file = self.file_path.clone().context("No file loaded")?;
            let report_dir = self.report_dir()?;

            // Hurl reads `.env` files strictly: give it copies that read the way runs and
            // the editor read them (`export`, single quotes), as `hurl-tools run` does.
            let env_copies = hurl_runner::dotenv::hurl_copies(&self.env_files, &report_dir)?;
            for env_file in &env_copies {
                base_args.push("--variables-file".to_string());
                base_args.push(env_file.display().to_string());
            }
            for (name, value) in &self.inline_variables {
                base_args.push("--variable".to_string());
                base_args.push(hurl_runner::dotenv::variable_arg(name, value));
            }

            let vars = self.project_variables();

            // Auth from settings, as a run has it. Sign-in that needs a person happens
            // before debugging (Hurl: Sign In), never in the middle of a session.
            let auth = {
                let (cfg, _) = hurl_runner::auth::load(&self.root, self.profile.as_deref())?;
                match cfg {
                    Some(cfg) => {
                        let text: BTreeMap<String, String> = vars
                            .iter()
                            .filter_map(|(k, v)| match v {
                                Value::String(s) => Some((k.clone(), s.clone())),
                                Value::Number(_) | Value::Bool(_) => {
                                    Some((k.clone(), v.to_string()))
                                }
                                _ => None,
                            })
                            .collect();
                        let cx = hurl_runner::auth::AuthContext {
                            resolver: hurl_runner::auth::Resolver::new(text, secrets.clone()),
                            cache_root: hurl_runner::auth::cache_root(&self.root),
                            http,
                            interaction: hurl_runner::auth::Interaction::Never,
                            profile: self.profile.clone(),
                            force_refresh: false,
                        };
                        let applied = hurl_runner::auth::prepare(&cfg, &cx)?;
                        secrets.extend(applied.secrets.clone());
                        Some(applied)
                    }
                    None => None,
                }
            };

            let mut host = hurl_script::ScriptHost::new(self.root.join(".hurl/scripts"))
                .with_inherited_dirs(hurl_runner::levels::inherited_script_dirs(&self.root));
            if let Some(ms) = self.scripts.timeout_ms {
                host = host.with_timeout(std::time::Duration::from_millis(ms));
            }
            if self.debug_scripts && (self.script_debug_events || self.client_starts_debugging) {
                let events = self.script_debug_events;
                host = host.with_debugging(hurl_script::Debugging {
                    on_wait: std::sync::Arc::new(move |t: &hurl_script::DebugTarget| {
                        request_script_debugging(t, events)
                    }),
                    attach_timeout: std::time::Duration::from_secs(15),
                });
            }
            let run = ScriptedRun {
                base_args,
                report_dir: report_dir.clone(),
                host,
                vars,
                sources: Default::default(),
                secrets,
                profile: self.profile.clone(),
                from_entry: None,
                to_entry: None,
                quiet: true,
                isolated: true,
                scripts: self.scripts.clone(),
                call_path: String::new(),
                depth: 0,
                auth,
                passed: hurl_runner::passing::Passed::new(&report_dir, Default::default()),
            };
            self.runner = Some(EntryRunner::new(run, &file, entries));
        }
        Ok(self.runner.as_mut().expect("runner was just built"))
    }

    /// Removes the session's report directory.
    fn cleanup(&mut self) {
        self.drop_flight();
        self.runner = None;
        self.control.remove_report_dir();
    }

    /// Takes in how the request at `entry_index` (0-based) went. Captures, cookies and
    /// variables that hooks set carry over to later requests, as in a normal run. Returns
    /// whether the file should stop (a runtime error), and pushes Debug Console output.
    fn take_outcome(
        &mut self,
        entry_index: usize,
        outcome: Result<hooks::EntryOutcome>,
        events: &mut SmallVec<[Event; 4]>,
    ) -> bool {
        let outcome = match outcome {
            Ok(o) => o,
            Err(e) => {
                self.last_error = format!("{e:#}");
                self.stop_reason = format!("Request {} failed: {e:#}", entry_index + 1);
                events.push(Event::output("stderr", format!("{e:#}\n")));
                return true;
            }
        };

        // Hurl's own errors (an undefined variable, a connection error): the adapter's
        // standard error is not shown anywhere, so they go to the Debug Console.
        if !outcome.stderr.trim().is_empty() {
            let mut text = outcome.stderr.clone();
            if !text.ends_with('\n') {
                text.push('\n');
            }
            events.push(Event::output("stderr", text));
        }
        self.show_logs(&outcome.logs, true, events);
        if let Some(entry) = &outcome.report_entry {
            for a in entry["asserts"].as_array().into_iter().flatten() {
                if a["success"] == Value::Bool(false) {
                    let line = a["line"].as_u64().unwrap_or(0);
                    // Hurl's own text above already has it, with the values.
                    if outcome.stderr.contains(&format!(":{line}:")) {
                        continue;
                    }
                    let message = a["message"].as_str().unwrap_or("assert failed");
                    events.push(Event::output("stderr", format!("line {line}: {message}\n")));
                }
            }
        }
        // As in a run: a failed assert or hook stops the file, unless settings say otherwise.
        let continue_on_error = self.settings.as_ref().is_some_and(|s| s.continue_on_error);
        let stop = outcome.stops_file(continue_on_error);
        if stop {
            let number = entry_index + 1;
            self.last_error = outcome.stderr.trim().to_string();
            if self.last_error.is_empty() {
                let failures = outcome.failures.iter().map(|(_, m)| m.as_str());
                self.last_error = failures.collect::<Vec<_>>().join("\n");
            }
            if let Some(reason) = &outcome.stop {
                self.stop_reason = format!("Request {number} stopped the file: {reason}");
                events.push(Event::output("console", format!("{}\n", self.stop_reason)));
            } else {
                self.stop_reason = match first_error_line(&self.last_error) {
                    Some(r) => format!("Request {number} failed: {r}"),
                    None => format!("Request {number} failed: the run stops here"),
                };
                let left = self.entries.len() - number;
                let rest = match left {
                    0 => String::new(),
                    1 => ", so the request after it doesn't run".to_string(),
                    n => format!(", so the {n} requests after it don't run"),
                };
                events.push(Event::output(
                    "stderr",
                    format!("Request {number} failed{rest}.\n"),
                ));
            }
        }

        if let Some(runner) = &self.runner {
            self.variables = runner
                .dynamic_variables()
                .iter()
                .map(|(k, v)| (k.clone(), plain_text(&self.shown(v))))
                .collect();
        }

        self.last_response = outcome.response.map(|r| {
            let body = r.body.unwrap_or_default();
            ResponseInfo {
                status: r.status,
                headers: r.headers.into_iter().map(|h| (h.name, h.value)).collect(),
                body_json: serde_json::from_str::<Value>(&body).ok(),
                body,
            }
        });
        stop
    }

    /// The 0-based lines that belong to the request at `entry_index`: from the comment
    /// block above it (`# @before` hooks, notes) up to the next request's comment block.
    fn entry_span(&self, entry_index: usize) -> std::ops::Range<u32> {
        let lines: Vec<&str> = self.content.lines().collect();
        let start_of = |method_line: u32| {
            let mut l = method_line;
            while l > 0
                && lines
                    .get(l as usize - 1)
                    .is_some_and(|t| t.trim_start().starts_with('#'))
            {
                l -= 1;
            }
            l
        };
        let start = if entry_index == 0 {
            0
        } else {
            start_of(self.entries[entry_index])
        };
        let end = self
            .entries
            .get(entry_index + 1)
            .map(|&m| start_of(m))
            .unwrap_or(u32::MAX);
        start..end
    }

    /// The program's file, as a stack frame names it.
    fn source_json(&self) -> Value {
        serde_json::json!({
            "name": self.file_path.as_ref()
                .and_then(|p| p.file_name())
                .map(|n| n.to_string_lossy().to_string()),
            "path": self.file_path.as_ref()
                .map(|p| p.to_string_lossy().to_string())
        })
    }

    /// Goes to the next request that didn't run already.
    fn advance(&mut self) {
        self.current_entry += 1;
        while self.skip.contains(&self.current_entry) {
            self.current_entry += 1;
        }
    }

    /// Returns the current line number (1-indexed for DAP).
    #[inline]
    fn current_line(&self) -> u32 {
        if self.current_entry < self.entries.len() {
            self.entries[self.current_entry] + 1
        } else {
            1
        }
    }

    /// Returns a display name for the current entry.
    fn current_entry_name(&self) -> String {
        if self.current_entry < self.entries.len() {
            let line_num = self.entries[self.current_entry] as usize;
            self.content
                .lines()
                .nth(line_num)
                .map(|l| l.trim().to_string())
                .unwrap_or_else(|| format!("Entry {}", self.current_entry + 1))
        } else {
            "End of file".to_string()
        }
    }
}

impl Drop for HurlDebugSession {
    fn drop(&mut self) {
        self.cleanup();
    }
}

/// Checks if a trimmed line starts with an HTTP method.
///
/// # Performance
///
/// Uses first-byte check as fast path before full string comparison.
#[inline]
fn is_http_method_line(trimmed: &str) -> bool {
    matches!(
        trimmed.as_bytes().first(),
        Some(b'G' | b'P' | b'D' | b'H' | b'O' | b'C' | b'T')
    ) && HTTP_METHODS.iter().any(|m| trimmed.starts_with(m))
}

// ============================================================================
// Debug Adapter
// ============================================================================

/// Hurl Debug Adapter.
///
/// Note: Uses direct session ownership since DAP communication is single-threaded.
struct HurlDebugAdapter {
    session: HurlDebugSession,
}

impl HurlDebugAdapter {
    fn new() -> Self {
        Self {
            session: HurlDebugSession::new(),
        }
    }

    /// Handles a DAP request and returns a response with any events.
    fn handle_request(&mut self, request: Request) -> (Response, SmallVec<[Event; 4]>) {
        let mut events = SmallVec::new();

        let mut response = match request.command.as_str() {
            "initialize" => self.handle_initialize(&request),
            "launch" => self.handle_launch(&request, &mut events),
            "setBreakpoints" => self.handle_set_breakpoints(&request),
            "configurationDone" => self.handle_configuration_done(&request, &mut events),
            "threads" => self.handle_threads(&request),
            "stackTrace" => self.handle_stack_trace(&request),
            "exceptionInfo" => self.handle_exception_info(&request),
            "scopes" => self.handle_scopes(&request),
            "variables" => self.handle_variables(&request),
            "setVariable" => self.handle_set_variable(&request),
            "evaluate" => self.handle_evaluate(&request, &mut events),
            "completions" => self.handle_completions(&request),
            "continue" => self.handle_continue(&request, &mut events),
            "next" => self.handle_step(&request, inside::Step::Over, &mut events),
            "stepIn" => self.handle_step(&request, inside::Step::In, &mut events),
            "stepOut" => self.handle_step(&request, inside::Step::Out, &mut events),
            "pause" => self.handle_pause(&request, &mut events),
            "disconnect" => self.handle_disconnect(&request, &mut events),
            "terminate" => self.handle_terminate(&request, &mut events),
            _ => Response::error(request.seq, format!("Unknown command: {}", request.command)),
        };
        response.command = request.command;

        (response, events)
    }

    /// Handles the initialize request.
    ///
    /// # Performance
    ///
    /// Returns pre-computed capabilities JSON.
    fn handle_initialize(&mut self, request: &Request) -> Response {
        let supports = |what: &str| {
            let args = request.arguments.as_ref();
            args.and_then(|a| a.get(what))
                .and_then(Value::as_bool)
                .unwrap_or(false)
        };
        self.session.client_starts_debugging = supports("supportsStartDebuggingRequest");
        self.session.client_invalidates = supports("supportsInvalidatedEvent");
        // Clone required: Response::success takes ownership of Value
        Response::success(request.seq, Some(CAPABILITIES_JSON.clone()))
    }

    /// Handles the launch request.
    ///
    /// Parses the hurl file and loads workspace variables from:
    /// - `.hurl/.env`, `.hurl/.env.local`, `.hurl/.env.<HURL_ENV>`
    /// - `.hurl/settings.json` (inline variables, variable files, profiles)
    /// - `.hurl/.env.cache`, or `.hurl/.env.cache.<profile>` with a profile
    /// - Launch config `variables` and `profile` fields
    fn handle_launch(&mut self, request: &Request, events: &mut SmallVec<[Event; 4]>) -> Response {
        let args = request.arguments.as_ref();

        let program = args.and_then(|a| a.get("program")).and_then(|p| p.as_str());

        match program {
            Some(path) => {
                let path = PathBuf::from(path);

                if let Err(e) = self.session.parse_file(&path) {
                    return Response::error(request.seq, format!("Failed to load file: {}", e));
                }

                // Extract workspace root from launch config (cwd field)
                let workspace_root = args.and_then(|a| a.get("cwd")).and_then(|c| c.as_str());

                // Extract profile from launch config
                let profile = args.and_then(|a| a.get("profile")).and_then(|p| p.as_str());

                // Extract inline variables from launch config
                let launch_variables = args
                    .and_then(|a| a.get("variables"))
                    .and_then(|v| v.as_object());

                self.session.script_debug_events = args
                    .and_then(|a| a.get("scriptDebugging"))
                    .and_then(Value::as_str)
                    == Some("event");
                self.session.debug_scripts = args
                    .and_then(|a| a.get("debugScripts"))
                    .and_then(Value::as_bool)
                    .unwrap_or(true);
                self.session.stop_on_entry = args
                    .and_then(|a| a.get("stopOnEntry"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                self.session.stop_at_line = args
                    .and_then(|a| a.get("stopAtLine"))
                    .and_then(Value::as_u64)
                    .map(|l| l as u32);

                // The launch configuration's own env file, relative to the project.
                let env_file = args
                    .and_then(|a| a.get("envFile"))
                    .and_then(Value::as_str)
                    .filter(|f| !f.is_empty())
                    .map(|f| match workspace_root {
                        Some(ws) => Path::new(ws).join(f),
                        None => PathBuf::from(f),
                    });
                if let Some(f) = env_file.as_deref().filter(|f| !f.is_file()) {
                    return Response::error(
                        request.seq,
                        format!("envFile not found: {}", f.display()),
                    );
                }

                // Load workspace variables (.env files, settings.json, profile, launch vars)
                self.session.load_workspace_variables(
                    workspace_root,
                    profile,
                    launch_variables,
                    env_file.as_deref(),
                );

                self.session.insecure = args
                    .and_then(|a| a.get("insecure"))
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                self.session.launched = true;
                events.push(Event::initialized());
                Response::success(request.seq, None)
            }
            None => Response::error(request.seq, "No program specified".to_string()),
        }
    }

    /// Handles the setBreakpoints request.
    fn handle_set_breakpoints(&mut self, request: &Request) -> Response {
        let args = request.arguments.as_ref();
        let source = args
            .and_then(|a| a.pointer("/source/path"))
            .and_then(Value::as_str)
            .map(|p| source_key(Path::new(p)));
        let is_hurl = source
            .as_deref()
            .is_some_and(|p| p.extension().is_some_and(|e| e == "hurl"));
        let lines: Vec<inside::Breakpoint> = args
            .and_then(|a| a.get("breakpoints"))
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .filter_map(|bp| {
                Some(inside::Breakpoint {
                    line: bp.get("line")?.as_u64()?.saturating_sub(1) as u32,
                    condition: bp
                        .get("condition")
                        .and_then(Value::as_str)
                        .filter(|c| !c.trim().is_empty())
                        .map(str::to_string),
                })
            })
            .collect();
        let breakpoints: Vec<Value> = lines
            .iter()
            .map(|b| {
                let line = b.line + 1;
                if is_hurl {
                    serde_json::json!({ "id": line, "verified": true, "line": line })
                } else {
                    // A hook script's breakpoint: the JavaScript debugger handles it.
                    serde_json::json!({ "verified": false, "line": line })
                }
            })
            .collect();
        if let Some(source) = source {
            if lines.is_empty() {
                self.session.breakpoints.remove(&source);
            } else {
                self.session.breakpoints.insert(source, lines);
            }
        }

        Response::success(
            request.seq,
            Some(serde_json::json!({
                "breakpoints": breakpoints
            })),
        )
    }

    /// Handles the configurationDone request.
    fn handle_configuration_done(
        &mut self,
        request: &Request,
        events: &mut SmallVec<[Event; 4]>,
    ) -> Response {
        if self.session.stop_on_entry {
            events.push(Event::stopped("entry", 1));
        } else {
            self.run_until_stop(events, false);
        }
        Response::success(request.seq, None)
    }

    /// Runs requests until one has a breakpoint (paused before it) or the file ends.
    /// `resume` runs the current request even if it has one: the session is paused there.
    fn run_until_stop(&mut self, events: &mut SmallVec<[Event; 4]>, mut resume: bool) {
        if self.session.failed {
            self.session.terminated = true;
            events.push(Event::terminated());
            return;
        }
        loop {
            if self.session.current_entry >= self.session.entries.len() {
                self.session.terminated = true;
                events.push(Event::terminated());
                break;
            }
            if !resume && self.stops_before_request(events) {
                events.push(Event::stopped("breakpoint", 1));
                break;
            }
            if self.session.control.pause.swap(false, Ordering::SeqCst) {
                events.push(Event::stopped("pause", 1));
                break;
            }
            resume = false;
            match self.run_request(inside::Go::Through, events) {
                inside::Ran::Paused => break,
                inside::Ran::Done(true) => {
                    self.pause_on_error(self.session.current_entry, events);
                    break;
                }
                inside::Ran::Done(false) => self.session.advance(),
            }
        }
    }

    /// Whether to pause before the current request: a breakpoint in it (its hook comments
    /// included, its response part not: that is reached later), or the launch's
    /// `stopAtLine`.
    fn stops_before_request(&mut self, events: &mut SmallVec<[Event; 4]>) -> bool {
        let entry = self.session.current_entry;
        let span = self.session.entry_span(entry);
        let here = |l: u32| span.contains(&l.saturating_sub(1));
        if self.session.stop_at_line.is_some_and(here) {
            self.session.stop_at_line = None;
            return true;
        }
        let breakpoints = self.session.entry_breakpoints(entry);
        breakpoints.iter().any(|b| self.condition_holds(b, events))
    }

    /// Pauses on a request that failed (Hurl stops the file there); the next step or
    /// continue ends the session.
    fn pause_on_error(&mut self, entry_idx: usize, events: &mut SmallVec<[Event; 4]>) {
        self.session.current_entry = entry_idx;
        self.session.failed = true;
        events.push(Event::stopped_on_error(self.session.stop_reason.clone(), 1));
    }

    /// Handles the threads request.
    ///
    /// # Performance
    ///
    /// Returns pre-computed threads JSON.
    fn handle_threads(&self, request: &Request) -> Response {
        // Clone required: Response::success takes ownership of Value
        Response::success(request.seq, Some(THREADS_JSON.clone()))
    }

    /// Handles the exceptionInfo request: why the request the session paused on failed.
    fn handle_exception_info(&self, request: &Request) -> Response {
        let full = &self.session.last_error;
        Response::success(
            request.seq,
            Some(serde_json::json!({
                "exceptionId": "Hurl",
                "description": self.session.stop_reason,
                "breakMode": "always",
                "details": { "message": self.session.stop_reason, "stackTrace": full }
            })),
        )
    }

    /// Handles the stackTrace request.
    fn handle_stack_trace(&self, request: &Request) -> Response {
        let (name, line) = if self.session.current_entry < self.session.entries.len() {
            let name = self.session.current_entry_name();
            (
                format!("Entry {}: {name}", self.session.current_entry + 1),
                self.session.current_line() as usize,
            )
        } else {
            // Past the last request: the file's last line, so editors can still show
            // where it stopped (nvim-dap warns "Source missing" without a source).
            let last = self.session.content.lines().count().max(1);
            ("End of file".to_string(), last)
        };
        let mut frames = self.inside_frames();
        frames.push(serde_json::json!({
            "id": 1,
            "name": name,
            "source": self.session.source_json(),
            "line": line,
            "column": 1
        }));
        let total = frames.len();
        Response::success(
            request.seq,
            Some(serde_json::json!({ "stackFrames": frames, "totalFrames": total })),
        )
    }

    /// Handles the scopes request.
    fn handle_scopes(&self, request: &Request) -> Response {
        let args = request.arguments.as_ref();
        let frame = args
            .and_then(|a| a.get("frameId"))
            .and_then(Value::as_i64)
            .unwrap_or(1);
        Response::success(
            request.seq,
            Some(serde_json::json!({ "scopes": self.scopes(frame) })),
        )
    }

    /// Handles the variables request.
    ///
    /// Variable references:
    /// - 1: Captured variables
    /// - 2: Response metadata (status, headers count)
    /// - 3: Headers (expanded)
    /// - 4: Response body root (JSON tree)
    /// - 5: Project variables (environment, .env files, settings, profile), secrets masked
    /// - 6-14: A request that is stepped into (see `inside.rs`)
    /// - 100+: Dynamic JSON tree nodes
    fn handle_variables(&mut self, request: &Request) -> Response {
        let mut variables = Vec::new();

        let reference = request
            .arguments
            .as_ref()
            .and_then(|a| a.get("variablesReference"))
            .and_then(|v| v.as_i64())
            .unwrap_or(0);

        if let Some(variables) = self.inside_variables(reference) {
            return Response::success(
                request.seq,
                Some(serde_json::json!({ "variables": variables })),
            );
        }
        match reference {
            1 => {
                // Captured variables
                for (name, value) in &self.session.variables {
                    variables.push(serde_json::json!({
                        "name": name,
                        "value": value,
                        "type": "string",
                        "evaluateName": name,
                        "variablesReference": 0
                    }));
                }
                variables.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
                if variables.is_empty() {
                    variables.push(serde_json::json!({
                        "name": "(no captures yet)",
                        "value": "",
                        "variablesReference": 0
                    }));
                }
            }
            PROJECT_VAR_REF => {
                let secrets: Vec<String> = match self.session.settings() {
                    Ok(s) => s
                        .secrets
                        .keys()
                        .chain(&s.secrets_file_names)
                        .cloned()
                        .collect(),
                    Err(_) => Vec::new(),
                };
                let mut known: BTreeMap<String, String> = self
                    .session
                    .project_variables()
                    .iter()
                    .map(|(k, v)| (k.clone(), plain_text(v)))
                    .collect();
                known.extend(secrets.into_iter().map(|n| (n, SECRET_MASK.to_string())));
                // A captured value takes the project's place, and shows with the captures.
                known.retain(|k, _| !self.session.variables.contains_key(k));
                for (name, value) in known {
                    variables.push(serde_json::json!({
                        "name": name,
                        "value": value,
                        "type": "string",
                        "evaluateName": name,
                        "variablesReference": 0
                    }));
                }
                if variables.is_empty() {
                    variables.push(serde_json::json!({
                        "name": "(no variables)",
                        "value": "",
                        "variablesReference": 0
                    }));
                }
            }
            2 => {
                // Response metadata
                if let Some(ref resp) = self.session.last_response {
                    variables.push(serde_json::json!({
                        "name": "status",
                        "value": resp.status.to_string(),
                        "type": "number",
                        "evaluateName": "status",
                        "variablesReference": 0
                    }));

                    variables.push(serde_json::json!({
                        "name": "headers",
                        "value": format!("{} headers", resp.headers.len()),
                        "type": "object",
                        "variablesReference": 3
                    }));
                } else {
                    variables.push(serde_json::json!({
                        "name": "(no response yet)",
                        "value": "",
                        "variablesReference": 0
                    }));
                }
            }
            3 => {
                // Headers (expanded)
                if let Some(ref resp) = self.session.last_response {
                    for (name, value) in &resp.headers {
                        variables.push(serde_json::json!({
                            "name": name,
                            "value": value,
                            "type": "string",
                            "variablesReference": 0
                        }));
                    }
                }
            }
            4 => {
                // Response body root (JSON tree)
                // Clone body_json to avoid borrow conflict with &mut self in json_to_variables
                let body_json = self
                    .session
                    .last_response
                    .as_ref()
                    .and_then(|r| r.body_json.clone());

                if let Some(json) = body_json {
                    variables = self.json_to_variables(&json, "$");
                } else if let Some(ref resp) = self.session.last_response {
                    if !resp.body.is_empty() {
                        // Not JSON, show as raw string
                        let preview = if resp.body.len() > 200 {
                            format!("{}... ({} bytes)", prefix(&resp.body, 200), resp.body.len())
                        } else {
                            resp.body.clone()
                        };
                        variables.push(serde_json::json!({
                            "name": "(raw)",
                            "value": preview,
                            "type": "string",
                            "variablesReference": 0
                        }));
                    } else {
                        variables.push(serde_json::json!({
                            "name": "(no response yet)",
                            "value": "",
                            "variablesReference": 0
                        }));
                    }
                } else {
                    variables.push(serde_json::json!({
                        "name": "(no response yet)",
                        "value": "",
                        "variablesReference": 0
                    }));
                }
            }
            ref_id if ref_id >= JSON_VAR_REF_START => {
                // Dynamic JSON tree node
                variables = match self.session.var_ref_paths.get(&ref_id).cloned() {
                    Some(VarRef::Path(path)) => self
                        .body_value(&path)
                        .map(|v| self.json_to_variables(&v, &path))
                        .unwrap_or_default(),
                    Some(VarRef::Matches(paths)) => paths
                        .iter()
                        .enumerate()
                        .filter_map(|(i, path)| {
                            let value = self.body_value(path)?;
                            let (display, type_str, var_ref) = self.json_value_info(&value, path);
                            Some(serde_json::json!({
                                "name": format!("[{i}]"),
                                "value": display,
                                "type": type_str,
                                "evaluateName": path,
                                "variablesReference": var_ref
                            }))
                        })
                        .collect(),
                    _ => Vec::new(),
                };
            }
            _ => {}
        }

        Response::success(
            request.seq,
            Some(serde_json::json!({
                "variables": variables
            })),
        )
    }

    /// The value at a JSONPath of the current response body.
    fn body_value(&self, path: &str) -> Option<Value> {
        let body = self.session.last_response.as_ref()?.body_json.as_ref()?;
        body.query(path).ok()?.first().map(|v| (*v).clone())
    }

    /// Converts a JSON value to DAP variables.
    ///
    /// Objects and arrays get variable references for expansion.
    fn json_to_variables(&mut self, value: &Value, parent_path: &str) -> Vec<Value> {
        let mut variables = Vec::new();

        match value {
            Value::Object(map) => {
                for (key, val) in map {
                    let child_path = json_child_path(parent_path, key);
                    let (display, type_str, var_ref) = self.json_value_info(val, &child_path);
                    variables.push(serde_json::json!({
                        "name": key,
                        "value": display,
                        "type": type_str,
                        "evaluateName": child_path,
                        "variablesReference": var_ref
                    }));
                }
            }
            Value::Array(arr) => {
                for (idx, val) in arr.iter().enumerate() {
                    let child_path = format!("{}[{}]", parent_path, idx);
                    let (display, type_str, var_ref) = self.json_value_info(val, &child_path);
                    variables.push(serde_json::json!({
                        "name": format!("[{}]", idx),
                        "value": display,
                        "type": type_str,
                        "evaluateName": child_path,
                        "variablesReference": var_ref
                    }));
                }
            }
            _ => {
                // Scalar at root level
                let (display, type_str, _) = self.json_value_info(value, parent_path);
                variables.push(serde_json::json!({
                    "name": "(value)",
                    "value": display,
                    "type": type_str,
                    "variablesReference": 0
                }));
            }
        }

        variables
    }

    /// Returns display string, type name, and variable reference for a JSON value.
    fn json_value_info(&mut self, value: &Value, path: &str) -> (String, &'static str, i64) {
        match value {
            Value::Null => ("null".to_string(), "null", 0),
            Value::Bool(b) => (b.to_string(), "boolean", 0),
            Value::Number(n) => (n.to_string(), "number", 0),
            Value::String(s) => {
                let display = if s.len() > 100 {
                    format!("\"{}...\"", prefix(s, 100))
                } else {
                    format!("\"{}\"", s)
                };
                (display, "string", 0)
            }
            Value::Array(arr) => {
                let ref_id = self.session.alloc_var_ref(VarRef::Path(path.to_string()));
                (format!("Array[{}]", arr.len()), "array", ref_id)
            }
            Value::Object(map) => {
                let ref_id = self.session.alloc_var_ref(VarRef::Path(path.to_string()));
                (format!("Object{{{} keys}}", map.len()), "object", ref_id)
            }
        }
    }

    /// Evaluates a JSONPath: its display text, and a reference when it can be expanded.
    fn evaluate_jsonpath(
        &mut self,
        expression: &str,
    ) -> std::result::Result<(String, i64), String> {
        let response = self.session.last_response.as_ref().ok_or(NO_RESPONSE)?;
        let body = response
            .body_json
            .as_ref()
            .ok_or("The response body is not JSON")?;
        let found = body
            .query_with_path(expression)
            .map_err(|e| format!("JSONPath error: {e}"))?;
        let expandable = |v: &Value| {
            v.as_object().is_some_and(|o| !o.is_empty())
                || v.as_array().is_some_and(|a| !a.is_empty())
        };
        let mut paths: Vec<String> = Vec::with_capacity(found.len());
        let mut values: Vec<&Value> = Vec::with_capacity(found.len());
        for f in found {
            values.push(f.val);
            paths.push(f.path);
        }
        // A single match shows as itself, several as a list.
        let (text, target) = match values.as_slice() {
            [] => ("(no match)".to_string(), None),
            [one] => (
                format_json_value(one),
                expandable(one).then(|| VarRef::Path(paths.remove(0))),
            ),
            many => (
                format_json_value(&Value::Array(many.iter().map(|v| (*v).clone()).collect())),
                Some(VarRef::Matches(paths)),
            ),
        };
        let reference = target.map_or(0, |t| self.session.alloc_var_ref(t));
        Ok((text, reference))
    }

    /// Fills the `{{name}}` templates of `text` with the values the next request would use.
    fn fill_templates(&mut self, text: &str) -> std::result::Result<String, String> {
        let mut filled = String::with_capacity(text.len());
        let mut rest = text;
        while let Some(start) = rest.find("{{") {
            let Some(len) = rest[start..].find("}}") else {
                break;
            };
            let name = rest[start + 2..start + len].trim();
            let value = match self.session.variable(name) {
                Some(value) => value,
                // `{{newUuid}}` and filters, as the engine fills them in.
                None => {
                    let (vars, secrets) = self.session.known_variables();
                    let placeholder = &rest[start..start + len + 2];
                    inspect::render(placeholder, &vars, &secrets, false)?
                }
            };
            filled.push_str(&rest[..start]);
            filled.push_str(&value);
            rest = &rest[start + len + 2..];
        }
        filled.push_str(rest);
        Ok(filled)
    }

    /// Handles the continue request.
    fn handle_continue(
        &mut self,
        request: &Request,
        events: &mut SmallVec<[Event; 4]>,
    ) -> Response {
        self.run_until_stop(events, true);

        Response::success(
            request.seq,
            Some(serde_json::json!({
                "allThreadsContinued": true
            })),
        )
    }

    /// Handles the next, stepIn and stepOut requests.
    fn handle_step(
        &mut self,
        request: &Request,
        step: inside::Step,
        events: &mut SmallVec<[Event; 4]>,
    ) -> Response {
        self.step(step, events);
        Response::success(request.seq, None)
    }

    /// Handles the pause request.
    fn handle_pause(&self, request: &Request, events: &mut SmallVec<[Event; 4]>) -> Response {
        events.push(Event::stopped("pause", 1));
        Response::success(request.seq, None)
    }

    /// Handles the terminate request: end the session (the adapter advertises
    /// supportsTerminateRequest).
    fn handle_terminate(
        &mut self,
        request: &Request,
        events: &mut SmallVec<[Event; 4]>,
    ) -> Response {
        self.session.terminated = true;
        self.session.cleanup();
        events.push(Event::terminated());
        Response::success(request.seq, None)
    }

    /// Handles the disconnect request.
    fn handle_disconnect(
        &mut self,
        request: &Request,
        events: &mut SmallVec<[Event; 4]>,
    ) -> Response {
        self.session.terminated = true;
        self.session.cleanup();
        events.push(Event::terminated());
        Response::success(request.seq, None)
    }
}

// ============================================================================
// Helper Functions
// ============================================================================

/// Sends an event while a request still runs, ahead of those that wait for its end.
fn send_now(event: &Event) {
    let mut buf = Vec::new();
    if let Err(e) = send_message(&mut std::io::stdout(), &mut buf, event) {
        tracing::warn!("Could not write to the client: {e}");
    }
}

/// The longest prefix of `s` of at most `max` bytes that ends on a character boundary.
fn prefix(s: &str, max: usize) -> &str {
    if s.len() <= max {
        return s;
    }
    let mut end = max;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

/// Asks the client to attach a JavaScript debugger to a hook that is about to run. V8
/// serves the inspector protocol at `ws_url`. With `as_event`, sends a `hurlScriptDebug`
/// event (the VS Code extension starts js-debug as a child session); otherwise sends DAP's
/// `startDebugging` request for clients that honor the configuration's type. Runs on the
/// adapter's thread, between its own messages.
fn request_script_debugging(target: &hurl_script::DebugTarget, as_event: bool) {
    let name = format!("{} {}()", target.script, target.phase.as_str());
    let message = if as_event {
        serde_json::json!({
            "seq": next_event_seq(),
            "type": "event",
            "event": "hurlScriptDebug",
            "body": { "name": name, "websocketAddress": target.ws_url }
        })
    } else {
        serde_json::json!({
            "seq": next_event_seq(),
            "type": "request",
            "command": "startDebugging",
            "arguments": {
                "request": "attach",
                "configuration": {
                    "type": "pwa-node",
                    "request": "attach",
                    "name": name,
                    "websocketAddress": target.ws_url,
                    "continueOnAttach": true,
                    // Stepping past the end of a script goes on, not into the code that runs it.
                    "skipFiles": ["<node_internals>/**", "hurl:*", "**/__hurl_hook__.js"],
                }
            }
        })
    };
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    let mut buf = Vec::new();
    if let Err(e) = send_message(&mut out, &mut buf, &message) {
        tracing::warn!("Could not ask the client to debug {}: {e}", target.script);
    }
}

/// A variable's value as a request sends it: strings without quotes.
fn plain_text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Formats a JSON value for display in the debugger.
fn format_json_value(value: &Value) -> String {
    match value {
        Value::Null => "null".to_string(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::String(s) => {
            if s.len() > 200 {
                format!("\"{}...\" ({} chars)", prefix(s, 200), s.len())
            } else {
                format!("\"{}\"", s)
            }
        }
        Value::Array(arr) => {
            if arr.is_empty() {
                "[]".to_string()
            } else {
                // Compact display for small arrays
                let compact = serde_json::to_string(value).unwrap_or_default();
                if compact.len() <= 100 {
                    compact
                } else {
                    format!("[...] ({} items)", arr.len())
                }
            }
        }
        Value::Object(map) => {
            if map.is_empty() {
                "{}".to_string()
            } else {
                // Compact display for small objects
                let compact = serde_json::to_string(value).unwrap_or_default();
                if compact.len() <= 100 {
                    compact
                } else {
                    format!("{{...}} ({} keys)", map.len())
                }
            }
        }
    }
}

// ============================================================================
// I/O Functions
// ============================================================================

/// Sends a DAP message using a single write call.
///
/// # Performance
///
/// Builds the complete message in the provided buffer before writing,
/// reducing syscalls to a single write per message.
fn send_message<W: Write>(writer: &mut W, buf: &mut Vec<u8>, msg: &impl Serialize) -> Result<()> {
    buf.clear();

    // Serialize JSON to buffer
    let json_start = buf.len();
    serde_json::to_writer(&mut *buf, msg)?;
    let json_len = buf.len() - json_start;

    // Prepend header by shifting content
    let header = format!("Content-Length: {}\r\n\r\n", json_len);
    let header_bytes = header.as_bytes();

    // Create final buffer with header + JSON
    let mut final_buf = Vec::with_capacity(header_bytes.len() + json_len);
    final_buf.extend_from_slice(header_bytes);
    final_buf.extend_from_slice(&buf[json_start..]);

    writer.write_all(&final_buf)?;
    writer.flush()?;

    tracing::trace!("Sent: {}", String::from_utf8_lossy(&buf[json_start..]));
    Ok(())
}

// ============================================================================
// Main
// ============================================================================

/// Largest message body the adapter reads (a client never sends one near this).
const MAX_MESSAGE_BYTES: usize = 64 * 1024 * 1024;

/// One framed message from the client, or why it could not be read.
enum Incoming {
    Message(Request),
    /// The stream ended.
    Eof,
    /// A message that could not be used: answered with an error, then skipped.
    Bad {
        seq: i64,
        reason: String,
    },
}

/// Reads one `Content-Length`-framed message. Any problem with one message (a bad header,
/// bad UTF-8, bad JSON, a missing `seq`) is returned as [`Incoming::Bad`] so the session
/// goes on; only an I/O error on the stream itself ends it.
fn read_message<R: BufRead>(reader: &mut R) -> std::io::Result<Incoming> {
    // Headers up to the blank line; only Content-Length matters (Content-Type is allowed).
    let mut length: Option<std::result::Result<usize, String>> = None;
    let mut saw_header = false;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line)? == 0 {
            return Ok(Incoming::Eof);
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            if saw_header {
                break;
            }
            continue; // stray blank line between messages
        }
        saw_header = true;
        if let Some((name, value)) = line.split_once(':') {
            if name.trim().eq_ignore_ascii_case("Content-Length") {
                length = Some(
                    value
                        .trim()
                        .parse::<usize>()
                        .map_err(|_| format!("invalid Content-Length {:?}", value.trim())),
                );
            }
        }
    }
    let length = match length {
        None => return Ok(bad(0, "message has no Content-Length header")),
        Some(Err(e)) => return Ok(bad(0, &e)),
        Some(Ok(n)) if n > MAX_MESSAGE_BYTES => {
            // Skip the body so the next message still lines up.
            std::io::copy(&mut reader.take(n as u64), &mut std::io::sink())?;
            return Ok(bad(
                0,
                &format!("message of {n} bytes is over the {MAX_MESSAGE_BYTES}-byte limit"),
            ));
        }
        Some(Ok(n)) => n,
    };
    let mut body = vec![0u8; length];
    reader.read_exact(&mut body)?;
    let Ok(text) = String::from_utf8(body) else {
        return Ok(bad(0, "message is not UTF-8"));
    };
    tracing::trace!("Received: {}", text);
    let value: Value = match serde_json::from_str(&text) {
        Ok(v) => v,
        Err(e) => return Ok(bad(0, &format!("message is not JSON: {e}"))),
    };
    let seq = value.get("seq").and_then(Value::as_i64).unwrap_or(0);
    match serde_json::from_value::<Request>(value) {
        Ok(request) => Ok(Incoming::Message(request)),
        Err(e) => Ok(bad(seq, &format!("message is not a DAP request: {e}"))),
    }
}

/// The gist of Hurl's error text: its first line without "error: ", plus the line
/// that points at the cause (`^^^ you must set the variable x`), when there is one.
fn first_error_line(text: &str) -> Option<String> {
    let first = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('['))?;
    let first = first.strip_prefix("error: ").unwrap_or(first).to_string();
    // An assert: `|   actual:   int <500>` and `|   expected: int <200>`.
    let side = |name: &str| {
        text.lines().find_map(|l| {
            let l = l
                .trim_start()
                .trim_start_matches(|c: char| c.is_ascii_digit());
            let l = l.trim_start().strip_prefix('|')?.trim();
            l.strip_prefix(name)
                .map(|v| v.trim_start_matches(':').trim().to_string())
        })
    };
    if let (Some(actual), Some(expected)) = (side("actual"), side("expected")) {
        return Some(format!("{first}: actual {actual}, expected {expected}"));
    }
    let cause = text
        .lines()
        .find_map(|l| {
            l.split_once('^')
                .map(|(_, r)| r.trim_start_matches('^').trim())
        })
        .filter(|c| !c.is_empty());
    Some(match cause {
        Some(c) => format!("{first}: {c}"),
        None => first,
    })
}

fn bad(seq: i64, reason: &str) -> Incoming {
    Incoming::Bad {
        seq,
        reason: reason.to_string(),
    }
}

/// Serves DAP messages from `reader` to `writer` until the stream ends or the session
/// terminates. A malformed message gets an error response and the session goes on.
fn serve<W: Write>(
    adapter: &mut HurlDebugAdapter,
    mut next_message: impl FnMut() -> std::io::Result<Incoming>,
    writer: &mut W,
) -> Result<()> {
    // Reusable message buffer
    let mut msg_buf = Vec::with_capacity(MSG_BUFFER_CAPACITY);
    loop {
        let request = match next_message()? {
            Incoming::Eof => break,
            Incoming::Bad { seq, reason } => {
                tracing::warn!("hurl-dap: {reason}");
                send_message(writer, &mut msg_buf, &Response::error(seq, reason))?;
                continue;
            }
            Incoming::Message(request) => request,
        };
        if request.msg_type == "response" {
            // The client's answer to a startDebugging request: nothing to do.
            continue;
        }

        // Response first, then events. Running on is answered before it starts, so the client
        // shows the session as running and isn't kept waiting while a hook is paused.
        // A step is answered when its request is done, as it always runs just one.
        let runs = runs_requests(&request);
        let early = matches!(request.command.as_str(), "configurationDone" | "continue");
        if early {
            let body = (request.command == "continue")
                .then(|| serde_json::json!({ "allThreadsContinued": true }));
            let mut response = Response::success(request.seq, body);
            response.command = request.command.clone();
            send_message(writer, &mut msg_buf, &response)?;
        }
        let (response, events) = adapter.handle_request(request);
        if runs {
            let control = &adapter.session.control;
            control.pause.store(false, Ordering::SeqCst);
            control.running.fetch_sub(1, Ordering::SeqCst);
        }
        if !early {
            send_message(writer, &mut msg_buf, &response)?;
        }

        // Then send any events
        for event in events {
            send_message(writer, &mut msg_buf, &event)?;
        }

        // Check if we should exit
        if adapter.session.terminated {
            tracing::debug!("Session terminated, exiting");
            break;
        }
    }
    Ok(())
}

/// Answers what can't wait for the requests that are running: Pause takes effect before the
/// next request, and Stop (or the stop half of Restart) ends the adapter at once.
fn answer_while_running(control: &Control, request: &Request) -> bool {
    if control.running.load(Ordering::SeqCst) <= 0 {
        return false;
    }
    let ends = matches!(request.command.as_str(), "disconnect" | "terminate");
    if !ends && request.command != "pause" {
        return false;
    }
    if !ends {
        control.pause.store(true, Ordering::SeqCst);
    }
    let mut response = Response::success(request.seq, None);
    response.command = request.command.clone();
    let mut out = std::io::stdout();
    let mut buf = Vec::new();
    let _ = send_message(&mut out, &mut buf, &response);
    if ends {
        let _ = send_message(&mut out, &mut buf, &Event::terminated());
        control.remove_report_dir();
        std::process::exit(0);
    }
    true
}

/// Runs the debug adapter over stdio.
pub fn main() -> Result<()> {
    tracing::debug!("hurl-dap: Starting Debug Adapter Protocol server");

    let mut adapter = HurlDebugAdapter::new();
    let control = adapter.session.control.clone();

    // Messages are read on their own thread, so the client can stop or pause the session
    // while a request runs or a hook is paused in the JavaScript debugger.
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        // Use larger buffers for better I/O performance
        let mut reader = BufReader::with_capacity(IO_BUFFER_SIZE, std::io::stdin().lock());
        loop {
            let message = read_message(&mut reader);
            let last = matches!(message, Err(_) | Ok(Incoming::Eof));
            if let Ok(Incoming::Message(request)) = &message {
                if answer_while_running(&control, request) {
                    continue;
                }
                if request.msg_type == "request" && runs_requests(request) {
                    control.running.fetch_add(1, Ordering::SeqCst);
                }
            }
            if tx.send(message).is_err() || last {
                break;
            }
        }
    });
    // Not locked for the whole session: the reading thread answers too.
    let mut writer = std::io::stdout();
    serve(
        &mut adapter,
        || rx.recv().unwrap_or(Ok(Incoming::Eof)),
        &mut writer,
    )?;

    tracing::debug!("hurl-dap: Exiting");
    Ok(())
}

/// `parent.key` for a plain member name, else `parent['key']` (RFC 9535 quoting), so
/// keys with dashes, spaces, dots or quotes still expand in the Variables pane.
fn json_child_path(parent: &str, key: &str) -> String {
    let mut chars = key.chars();
    let plain = matches!(chars.next(), Some(c) if c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_');
    if plain {
        return format!("{parent}.{key}");
    }
    let mut quoted = String::with_capacity(key.len() + 2);
    for c in key.chars() {
        match c {
            '\\' => quoted.push_str("\\\\"),
            '\'' => quoted.push_str("\\'"),
            c if (c as u32) < 0x20 => quoted.push_str(&format!("\\u{:04x}", c as u32)),
            c => quoted.push(c),
        }
    }
    format!("{parent}['{quoted}']")
}

#[cfg(test)]
mod tests {

    //! Regression test suite. Do not modify existing tests — only add new ones for new features.

    use super::*;
    use serde_json::json;

    fn frame(body: &str) -> String {
        format!("Content-Length: {}\r\n\r\n{body}", body.len())
    }

    /// Feeds `input` to a fresh adapter and returns the messages it wrote.
    fn serve_all(input: &str) -> Vec<Value> {
        let mut adapter = HurlDebugAdapter::new();
        let mut reader = std::io::Cursor::new(input.as_bytes().to_vec());
        let mut out = Vec::new();
        serve(&mut adapter, || read_message(&mut reader), &mut out).expect("serve");
        let text = String::from_utf8(out).unwrap();
        text.split("Content-Length: ")
            .filter(|p| !p.is_empty())
            .map(|p| serde_json::from_str(p.split_once("\r\n\r\n").unwrap().1).unwrap())
            .collect()
    }

    #[test]
    fn malformed_messages_get_errors_and_the_session_goes_on() {
        let mut input = String::new();
        input += &frame("{not json");
        input += &frame(r#"{"type":"request","command":"initialize"}"#); // no seq
        input += "Content-Length: nope\r\n\r\n";
        input += "Content-Type: application/json\r\n\r\n"; // no length
        input += &frame(r#"{"seq":7,"type":"request","command":"initialize","arguments":{}}"#);
        let out = serve_all(&input);
        let responses: Vec<&Value> = out.iter().filter(|m| m["type"] == "response").collect();
        assert_eq!(responses.len(), 5, "{out:?}");
        for r in &responses[..4] {
            assert_eq!(r["success"], false, "{r}");
        }
        assert!(responses[0]["message"]
            .as_str()
            .unwrap()
            .contains("not JSON"));
        assert!(responses[1]["message"]
            .as_str()
            .unwrap()
            .contains("not a DAP request"));
        assert!(responses[2]["message"]
            .as_str()
            .unwrap()
            .contains("Content-Length"));
        assert_eq!(responses[4]["request_seq"], 7);
        assert_eq!(
            responses[4]["success"], true,
            "initialize still works after bad input"
        );
    }

    #[test]
    fn responses_name_their_command() {
        // VS Code maps source paths in responses to the remote machine (Remote SSH, WSL,
        // containers) by the response's command; without it, stackTrace sources open locally.
        let mut input = String::new();
        input += &frame(r#"{"seq":1,"type":"request","command":"initialize","arguments":{}}"#);
        input += &frame(r#"{"seq":2,"type":"request","command":"threads"}"#);
        input += &frame(
            r#"{"seq":3,"type":"request","command":"stackTrace","arguments":{"threadId":1}}"#,
        );
        input += &frame(r#"{"seq":4,"type":"request","command":"bogus"}"#);
        let out = serve_all(&input);
        let commands: Vec<&str> = out
            .iter()
            .filter(|m| m["type"] == "response")
            .map(|m| m["command"].as_str().unwrap_or("<missing>"))
            .collect();
        assert_eq!(commands, ["initialize", "threads", "stackTrace", "bogus"]);
    }

    #[test]
    fn headers_in_any_order_and_case_are_read() {
        let body = r#"{"seq":1,"type":"request","command":"initialize","arguments":{}}"#;
        let input = format!(
            "content-type: application/json\r\ncontent-length: {}\r\n\r\n{body}",
            body.len()
        );
        let out = serve_all(&input);
        assert_eq!(out[0]["success"], true, "{out:?}");
    }

    #[test]
    fn json_child_paths_quote_keys_jsonpath_needs_quoted() {
        use jsonpath_rust::JsonPath;
        let doc = serde_json::json!({"a-b": {"x y": {"it's": [1, {"ok.k": true}]}}, "plain_1": 2});
        assert_eq!(json_child_path("$", "plain_1"), "$.plain_1");
        let p = json_child_path("$", "a-b");
        assert_eq!(p, "$['a-b']");
        let p = json_child_path(&p, "x y");
        let p = json_child_path(&p, "it's");
        assert_eq!(p, r"$['a-b']['x y']['it\'s']");
        let p = json_child_path(&format!("{p}[1]"), "ok.k");
        let found = doc.query(&p).expect("the generated path parses");
        assert_eq!(found, vec![&serde_json::json!(true)]);
    }

    // ========================================================================
    // is_http_method_line
    // ========================================================================

    #[test]
    fn method_get() {
        assert!(is_http_method_line("GET https://example.com/api"));
    }

    #[test]
    fn method_post() {
        assert!(is_http_method_line("POST url"));
    }

    #[test]
    fn not_method() {
        assert!(!is_http_method_line("Content-Type: json"));
    }

    #[test]
    fn method_empty() {
        assert!(!is_http_method_line(""));
    }

    // ========================================================================
    // format_json_value
    // ========================================================================

    #[test]
    fn format_null() {
        assert_eq!(format_json_value(&Value::Null), "null");
    }

    #[test]
    fn format_bool() {
        assert_eq!(format_json_value(&Value::Bool(true)), "true");
    }

    #[test]
    fn format_number() {
        assert_eq!(format_json_value(&json!(42)), "42");
    }

    #[test]
    fn format_short_string() {
        assert_eq!(format_json_value(&json!("hello")), "\"hello\"");
    }

    #[test]
    fn format_long_multibyte_string() {
        let long = "é".repeat(150);
        let out = format_json_value(&Value::String(long));
        assert!(out.ends_with("(300 chars)"), "{out}");
    }

    #[test]
    fn format_long_string() {
        let long = "a".repeat(300);
        let result = format_json_value(&json!(long));
        // Truncates at 200 chars with "..." suffix and char count
        let expected = format!("\"{}...\" ({} chars)", &long[..200], 300);
        assert_eq!(result, expected);
    }

    #[test]
    fn format_array() {
        let val = json!([1, 2, 3]);
        let result = format_json_value(&val);
        // Small array renders as compact JSON
        assert_eq!(result, "[1,2,3]");
    }

    // ========================================================================
    // Protocol Messages
    // ========================================================================

    #[test]
    fn response_success() {
        let body = json!({"key": "value"});
        let resp = Response::success(7, Some(body.clone()));

        assert!(resp.success);
        assert_eq!(resp.request_seq, 7);
        assert_eq!(resp.msg_type, "response");
        assert!(resp.message.is_none());
        assert_eq!(resp.body, Some(body));
    }

    #[test]
    fn response_error() {
        let resp = Response::error(12, "something went wrong".to_string());

        assert!(!resp.success);
        assert_eq!(resp.request_seq, 12);
        assert_eq!(resp.msg_type, "response");
        assert_eq!(resp.message, Some("something went wrong".to_string()));
        assert!(resp.body.is_none());
    }

    #[test]
    fn event_stopped() {
        let evt = Event::stopped("breakpoint", 1);

        assert_eq!(evt.msg_type, "event");
        assert_eq!(evt.event, "stopped");
        let body = evt.body.as_ref().expect("stopped event should have body");
        assert_eq!(body["reason"], "breakpoint");
        assert_eq!(body["threadId"], 1);
    }

    #[test]
    fn error_gist_names_the_cause() {
        let text = "[sign.js info] hi\nerror: Undefined variable\n  --> a.hurl:6:29\n   |\n 6 | GET {{x}}\n   |     ^^^ you must set the variable x\n";
        assert_eq!(
            first_error_line(text).as_deref(),
            Some("Undefined variable: you must set the variable x")
        );
        assert_eq!(first_error_line("").as_deref(), None);
        let assert = "error: Assert failure\n  --> a.hurl:5:0\n   |\n 5 | jsonpath \"$.name\" == \"Bo\"\n   |   actual:   string <Leanne>\n   |   expected: string <Bo>\n";
        assert_eq!(
            first_error_line(assert).as_deref(),
            Some("Assert failure: actual string <Leanne>, expected string <Bo>")
        );
    }

    #[test]
    fn event_terminated() {
        let evt = Event::terminated();

        assert_eq!(evt.msg_type, "event");
        assert_eq!(evt.event, "terminated");
        assert!(evt.body.is_none());
    }
}
