//! Hurl Runner - Execute Hurl Files with Configuration Support
//!
//! A CLI tool that reads `hurl.settings.json` or `hurl.config` configuration files
//! and executes .hurl files with the specified settings.
//!
//! # Features
//!
//! - Automatic config file discovery (searches current and parent directories)
//! - Support for JSON and TOML config formats
//! - Profile-based configuration for different environments
//! - Automatic .env file discovery and loading
//! - Pass-through to hurl with all configuration options
//!
//! # Performance
//!
//! Optimized with:
//! - jemalloc allocator for reduced fragmentation
//! - Pre-allocated argument vectors with capacity hints
//! - SmallVec for small collections to avoid heap allocation
//! - Lazy static initialization for default values
//! - Minimal string allocations using static strings where possible

pub mod auth;
pub mod cookie_jar;
pub mod dataflow;
pub mod dotenv;
pub mod git_ignore;
pub mod header_check;
pub mod history;
pub mod hooks;
pub mod jsonc;
pub mod levels;
pub mod logging;
pub mod partial;
pub mod passing;
pub mod reports;
pub mod request_edit;
pub mod runlog;
pub mod trace;

use hurl_script::profile_files::capture_file;
pub use hurl_script::profile_files::cookie_jar as cookie_jar_file;

use anyhow::{Context, Result};
use chrono::Utc;
use clap::Parser;
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use smallvec::SmallVec;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

// ============================================================================
// Constants and Pre-computed Data
// ============================================================================

/// Default retry interval in milliseconds.
const DEFAULT_RETRY_INTERVAL: u64 = 1000;

/// Estimated number of arguments for pre-allocation.
const ESTIMATED_ARG_COUNT: usize = 64;

/// Environment file patterns to discover.
static ENV_PATTERNS: &[&str] = &[".hurl/.env", ".hurl/.env.local"];

/// Config file name.
static CONFIG_FILE: &str = ".hurl/settings.json";

/// Special variable keys that should not be passed as --variable.
static SPECIAL_VAR_KEYS: Lazy<[&str; 6]> = Lazy::new(|| {
    [
        "files",
        "secrets",
        "secrets_file",
        "secretsFile",
        "required_secrets",
        "requiredSecrets",
    ]
});

// ============================================================================
// CLI Arguments
// ============================================================================

/// Hurl file executor with config file support.
#[derive(Parser, Debug)]
#[command(name = "hurl-runner")]
#[command(about = "Execute Hurl files with hurl.config support")]
#[command(args_conflicts_with_subcommands = true)]
struct Args {
    #[command(subcommand)]
    command: Option<Command>,

    #[command(flatten)]
    run: Option<RunArgs>,
}

/// Arguments for running Hurl files.
#[derive(clap::Args, Debug)]
struct RunArgs {
    /// Input .hurl files or folders (if omitted, uses files.patterns from config)
    files: Vec<PathBuf>,

    /// The folders among `files` as given, which their .hurl files have replaced
    #[arg(skip)]
    folders: Vec<PathBuf>,

    /// Settings file to use instead of the project's `.hurl/settings.json` (found in the current or a parent directory)
    #[arg(short, long)]
    config: Option<PathBuf>,

    /// Profile to use from config
    #[arg(short, long)]
    profile: Option<String>,

    /// Where to write the results: the last response body (text), the results document
    /// (json), or a report (html: a folder; junit, tap: a file)
    #[arg(short, long)]
    output: Option<PathBuf>,

    /// Format of --output: text, json, html, junit, tap
    #[arg(short, long, default_value = "text", value_parser = ["text", "json", "html", "junit", "tap"], requires_if("json", "output"), requires_if("html", "output"), requires_if("junit", "output"), requires_if("tap", "output"))]
    format: String,

    /// Verbose output
    #[arg(short, long)]
    verbose: bool,

    /// Run only the entry containing this line number (1-indexed)
    #[arg(long, value_parser = clap::value_parser!(u32).range(1..))]
    at_line: Option<u32>,

    /// Run every entry up to and including the one containing this line (1-indexed)
    #[arg(long, conflicts_with = "at_line", value_parser = clap::value_parser!(u32).range(1..))]
    to_line: Option<u32>,

    /// Run every entry from the one containing this line (1-indexed) to the end, or to
    /// --to-line's entry when both are given (a range of entries)
    #[arg(long, conflicts_with = "at_line", value_parser = clap::value_parser!(u32).range(1..))]
    from_line: Option<u32>,

    /// Keep what scripts set with vars.set() for later runs too, as the editors do. What
    /// requests capture is always kept
    #[arg(long, hide = true)]
    cache_captures: bool,

    /// File to keep captured values in (default: .hurl/.env.cache, or
    /// .hurl/.env.cache.<profile> with --profile)
    #[arg(long)]
    cache_file: Option<PathBuf>,

    /// Disable colored output
    #[arg(long)]
    no_color: bool,

    /// Define a secret variable (value hidden in output)
    #[arg(long, value_name = "NAME=VALUE")]
    secret: Vec<String>,

    /// Set a variable for this run; wins over settings, profiles and .env files
    #[arg(long, value_name = "NAME=VALUE")]
    variable: Vec<String>,

    /// File containing secret variables
    #[arg(long, value_name = "FILE")]
    secrets_file: Option<PathBuf>,

    /// Print structured results as one JSON document on stdout instead of response
    /// bodies (used by editors: entries, asserts, captures, timings, bodies)
    #[arg(long)]
    json: bool,

    /// Log level: off, error, warn (default), info, debug, trace (also HURL_TOOLS_LOG)
    #[arg(long, value_name = "LEVEL")]
    log_level: Option<String>,

    /// Write the run's trace (every step, hook, variable, cookie and error, in order) as JSON
    #[arg(long, value_name = "FILE")]
    trace: Option<PathBuf>,
}

#[derive(clap::Subcommand, Debug)]
enum Command {
    /// Run Hurl files (default command)
    Run(RunArgs),
}

// ============================================================================
// Configuration Structures
// ============================================================================

/// Main configuration structure matching hurl.config.
#[derive(Debug, Default, Clone, Deserialize)]
struct HurlConfig {
    #[serde(default)]
    http: HttpConfig,
    #[serde(default)]
    output: OutputConfig,
    #[serde(default)]
    run: RunConfig,
    #[serde(default)]
    variables: VariablesConfig,
    #[serde(default)]
    reports: ReportsConfig,
    #[serde(default)]
    cookies: CookiesConfig,
    #[serde(default)]
    files: FilesConfig,
    #[serde(default)]
    netrc: NetrcConfig,
    #[serde(default)]
    profiles: HashMap<String, ProfileConfig>,
    /// JavaScript hooks run around every request (`.hurl/scripts/`).
    #[serde(default)]
    scripts: hooks::ScriptsConfig,
    /// Run history (`.hurl/history/`).
    #[serde(default)]
    history: history::HistoryConfig,
    /// The settings file each inline variable came from, when levels were merged.
    #[serde(skip)]
    inline_origins: HashMap<String, PathBuf>,
    /// Authentication for every request (`docs/AUTH.md`): an object, `"none"` or absent.
    #[serde(default)]
    auth: Value,
    /// `auth`, ready for requests (tokens fetched, credentials read).
    #[serde(skip)]
    auth_applied: Option<auth::Applied>,
}

/// HTTP-related configuration options.
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HttpConfig {
    #[serde(alias = "aws_sigv4")]
    aws_sigv4: Option<String>,
    cacert: Option<PathBuf>,
    cert: Option<String>,
    #[serde(default)]
    compressed: bool,
    /// Unset: Hurl's default. Only set options reach Hurl (and its copied cURL command).
    #[serde(alias = "connect_timeout")]
    connect_timeout: Option<u64>,
    /// One `HOST1:PORT1:HOST2:PORT2`, or a list.
    #[serde(default, alias = "connect_to", deserialize_with = "one_or_many")]
    connect_to: Vec<String>,
    /// HTTP Digest authentication (with `user`).
    #[serde(default)]
    digest: bool,
    #[serde(default)]
    headers: Vec<String>,
    #[serde(alias = "http_version")]
    http_version: Option<String>,
    #[serde(default)]
    insecure: bool,
    #[serde(default)]
    ipv4: bool,
    #[serde(default)]
    ipv6: bool,
    key: Option<PathBuf>,
    #[serde(alias = "limit_rate")]
    limit_rate: Option<u64>,
    /// Follow redirects. Off unless asked for, as in Hurl.
    #[serde(default)]
    location: bool,
    #[serde(default, alias = "location_trusted")]
    location_trusted: bool,
    #[serde(alias = "max_filesize")]
    max_filesize: Option<u64>,
    #[serde(alias = "max_redirs")]
    max_redirs: Option<i32>,
    #[serde(alias = "max_time")]
    max_time: Option<u64>,
    #[serde(default)]
    negotiate: bool,
    /// Request headers to remove (`--no-header`), like `User-Agent`.
    #[serde(default, alias = "no_headers")]
    no_headers: Vec<String>,
    noproxy: Option<String>,
    #[serde(default)]
    ntlm: bool,
    #[serde(default, alias = "path_as_is")]
    path_as_is: bool,
    pinnedpubkey: Option<String>,
    proxy: Option<String>,
    /// Headers sent only to the proxy (`--proxy-header`), like `Proxy-Authorization: …`.
    #[serde(default, alias = "proxy_headers")]
    proxy_headers: Vec<String>,
    /// One `HOST:PORT:ADDR`, or a list.
    #[serde(default, deserialize_with = "one_or_many")]
    resolve: Vec<String>,
    #[serde(default, alias = "ssl_no_revoke")]
    ssl_no_revoke: bool,
    /// Lowest and highest TLS version allowed: "1.0", "1.1", "1.2", "1.3" (or "default").
    #[serde(alias = "tls_min")]
    tls_min: Option<String>,
    #[serde(alias = "tls_max")]
    tls_max: Option<String>,
    #[serde(alias = "unix_socket")]
    unix_socket: Option<PathBuf>,
    user: Option<String>,
    #[serde(alias = "user_agent")]
    user_agent: Option<String>,
}

/// Output-related configuration options.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct OutputConfig {
    #[serde(default = "default_true")]
    color: bool,
    #[serde(alias = "curl_export")]
    curl_export: Option<PathBuf>,
    #[serde(default = "default_error_format", alias = "error_format")]
    error_format: String,
    #[serde(default, alias = "include_headers")]
    include_headers: bool,
    #[serde(default)]
    json: bool,
    #[serde(default, alias = "no_output")]
    no_output: bool,
    #[serde(default, alias = "no_pretty")]
    no_pretty: bool,
    #[serde(alias = "output_file")]
    output_file: Option<PathBuf>,
    #[serde(default = "default_true")]
    pretty: bool,
    #[serde(default = "default_true", alias = "progress_bar")]
    progress_bar: bool,
    #[serde(default)]
    verbose: bool,
    #[serde(default, alias = "very_verbose")]
    very_verbose: bool,
    /// "brief", "verbose" or "debug" (`--verbosity`).
    verbosity: Option<String>,
    /// Print the last response body even when the run fails (`--fail-with-body`).
    #[serde(default, alias = "fail_with_body")]
    fail_with_body: bool,
}

impl Default for OutputConfig {
    fn default() -> Self {
        Self {
            color: true,
            curl_export: None,
            error_format: "short".to_string(),
            include_headers: false,
            json: false,
            no_output: false,
            no_pretty: false,
            output_file: None,
            pretty: true,
            progress_bar: true,
            verbose: false,
            very_verbose: false,
            verbosity: None,
            fail_with_body: false,
        }
    }
}

/// Run-related configuration options.
#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct RunConfig {
    #[serde(default, alias = "continue_on_error")]
    continue_on_error: bool,
    #[serde(default)]
    delay: u64,
    #[serde(alias = "from_entry")]
    from_entry: Option<u32>,
    /// Skip every assert (`--no-assert`).
    #[serde(
        default,
        alias = "ignore_asserts",
        alias = "noAssert",
        alias = "no_assert"
    )]
    ignore_asserts: bool,
    /// Compare JSONPath results as they are, without coercing them (`--no-jsonpath-coercion`).
    #[serde(default, alias = "no_jsonpath_coercion")]
    no_jsonpath_coercion: bool,
    #[serde(default = "default_jobs")]
    jobs: u32,
    #[serde(default)]
    parallel: bool,
    #[serde(default = "default_repeat")]
    repeat: i32,
    #[serde(default)]
    retry: i32,
    #[serde(default = "default_retry_interval", alias = "retry_interval")]
    retry_interval: u64,
    /// Hurl's `--test` mode. Off unless asked for, also when other `run` options are set
    /// (it used to switch on with any of them).
    #[serde(default)]
    test: bool,
    #[serde(alias = "to_entry")]
    to_entry: Option<u32>,
}

/// The same values as an empty `run` section, for settings without one.
impl Default for RunConfig {
    fn default() -> Self {
        Self {
            continue_on_error: false,
            delay: 0,
            from_entry: None,
            ignore_asserts: false,
            no_jsonpath_coercion: false,
            jobs: default_jobs(),
            parallel: false,
            repeat: default_repeat(),
            retry: 0,
            retry_interval: default_retry_interval(),
            test: false,
            to_entry: None,
        }
    }
}

/// Variables configuration.
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct VariablesConfig {
    #[serde(default, alias = "inline")]
    inline: HashMap<String, serde_json::Value>,
    #[serde(default)]
    files: Vec<PathBuf>,
    #[serde(default)]
    secrets: HashMap<String, String>,
    #[serde(alias = "secrets_file")]
    secrets_file: Option<PathBuf>,
    /// Secret names each user provides outside the repo (`HURL_SECRET_<name>`).
    #[serde(default, alias = "required_secrets")]
    required_secrets: Vec<String>,
}

/// Required secrets with no value from `--secret`, settings or `HURL_SECRET_<name>`.
fn missing_required_secrets(
    variables: &VariablesConfig,
    env_has: impl Fn(&str) -> bool,
) -> Vec<String> {
    variables
        .required_secrets
        .iter()
        .filter(|n| !variables.secrets.contains_key(*n) && !env_has(&format!("HURL_SECRET_{n}")))
        .cloned()
        .collect()
}

/// Report output configuration.
#[derive(Debug, Default, Clone, Deserialize)]
struct ReportsConfig {
    html: Option<PathBuf>,
    json: Option<PathBuf>,
    junit: Option<PathBuf>,
    tap: Option<PathBuf>,
}

/// Cookie configuration.
#[derive(Debug, Default, Clone, Deserialize)]
struct CookiesConfig {
    input: Option<PathBuf>,
    output: Option<PathBuf>,
    /// Keep cookies between runs and files in the project's jar ([`cookie_jar_file`]), so a
    /// login in one file serves the others. On unless `"persist": false`, or `input` /
    /// `output` name files of their own.
    persist: Option<bool>,
    /// `false` turns Hurl's cookie engine off (`--no-cookie-store`): requests share no
    /// cookies, and none are kept.
    enabled: Option<bool>,
    /// This run's own copy of the project jar, merged back when the run ends, so runs at
    /// the same time don't overwrite each other's cookies. Set by the runner, not settings.
    #[serde(skip)]
    run_jar: Option<PathBuf>,
    /// The profile the run uses: each has a jar of its own. Set with the profile.
    #[serde(skip)]
    profile: Option<String>,
}

impl CookiesConfig {
    /// Cookies kept in the project's jar between runs.
    fn uses_project_jar(&self) -> bool {
        self.enabled.unwrap_or(true)
            && self.persist.unwrap_or(true)
            && self.input.is_none()
            && self.output.is_none()
    }

    /// The project's jar for the run's profile, relative to the project.
    fn project_jar(&self) -> PathBuf {
        cookie_jar_file(Path::new(""), self.profile.as_deref())
    }
}

/// Whether `dir` is a project folder: it has `.hurl/` and is not itself inside one. A file
/// kept in `.hurl/` (the scratch file in `.hurl/cache/`) belongs to the project above, even
/// once its results were cached in a `.hurl/cache/.hurl/` of their own.
pub fn is_project_dir(dir: &Path) -> bool {
    dir.join(".hurl").is_dir() && !dir.components().any(|c| c.as_os_str() == ".hurl")
}

/// File handling configuration.
#[derive(Debug, Default, Clone, Deserialize)]
struct FilesConfig {
    root: Option<PathBuf>,
    #[serde(default)]
    patterns: Vec<String>,
}

/// Netrc configuration.
#[derive(Debug, Default, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
struct NetrcConfig {
    #[serde(default)]
    enabled: bool,
    file: Option<PathBuf>,
    #[serde(default)]
    optional: bool,
}

/// Profile-specific configuration overrides.
#[derive(Debug, Default, Clone, Deserialize)]
struct ProfileConfig {
    #[serde(default)]
    variables: HashMap<String, serde_json::Value>,
    /// Overrides `http.insecure`, either way.
    insecure: Option<bool>,
    retry: Option<i32>,
    /// Laid over the settings' `auth`: key by key, or replacing it for another method.
    auth: Option<Value>,
}

// ============================================================================
// Default Value Functions
// ============================================================================

#[inline]
fn default_error_format() -> String {
    "short".to_string()
}

#[inline]
fn default_jobs() -> u32 {
    1
}

#[inline]
fn default_repeat() -> i32 {
    1
}

#[inline]
fn default_retry_interval() -> u64 {
    DEFAULT_RETRY_INTERVAL
}

#[inline]
fn default_true() -> bool {
    true
}

/// A string or a list of strings (`"resolve": "a:80:127.0.0.1"` or `["…", "…"]`).
fn one_or_many<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<String>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum OneOrMany {
        One(String),
        Many(Vec<String>),
    }
    Ok(match Option::<OneOrMany>::deserialize(d)? {
        None => Vec::new(),
        Some(OneOrMany::One(s)) => vec![s],
        Some(OneOrMany::Many(v)) => v,
    })
}

// ============================================================================
// TOML to JSON Conversion
// ============================================================================

/// Converts a TOML value to a JSON value.
///
/// Handles the special case of the variables section where inline variables
/// need to be nested under an "inline" key.
fn toml_to_json(toml: toml::Value) -> serde_json::Value {
    match toml {
        toml::Value::String(s) => serde_json::Value::String(s),
        toml::Value::Integer(i) => serde_json::json!(i),
        toml::Value::Float(f) => serde_json::json!(f),
        toml::Value::Boolean(b) => serde_json::Value::Bool(b),
        toml::Value::Datetime(d) => serde_json::Value::String(d.to_string()),
        toml::Value::Array(arr) => {
            serde_json::Value::Array(arr.into_iter().map(toml_to_json).collect())
        }
        toml::Value::Table(table) => {
            let mut map = serde_json::Map::new();

            if SPECIAL_VAR_KEYS.iter().any(|k| table.contains_key(*k)) {
                let mut inline_vars = serde_json::Map::new();
                let special_keys = *SPECIAL_VAR_KEYS;

                for (k, v) in table {
                    if special_keys.contains(&k.as_str()) {
                        map.insert(k, toml_to_json(v));
                    } else {
                        inline_vars.insert(k, toml_to_json(v));
                    }
                }

                if !inline_vars.is_empty() {
                    map.insert("inline".to_string(), serde_json::Value::Object(inline_vars));
                }
            } else {
                for (k, v) in table {
                    map.insert(k, toml_to_json(v));
                }
            }

            serde_json::Value::Object(map)
        }
    }
}

// ============================================================================
// Configuration Loading
// ============================================================================

impl HurlConfig {
    /// Loads configuration from the specified path or discovers it automatically.
    ///
    /// # Config File Discovery
    ///
    /// If no path is specified, searches current and parent directories for:
    /// 1. `hurl.settings.json`
    /// 2. `hurl.config`
    fn load(path: Option<&Path>) -> Result<Self> {
        if path.is_none() {
            // The workspace's and projects' settings, the nearest winning.
            let lv = levels::levels(&std::env::current_dir()?);
            if lv.iter().any(|l| l.settings_path().is_file()) {
                for l in &lv {
                    let p = l.settings_path();
                    if let Ok(text) = fs::read_to_string(&p) {
                        jsonc::parse(&text)
                            .map_err(anyhow::Error::msg)
                            .with_context(|| {
                                format!("Failed to parse JSON config: {}", p.display())
                            })?;
                    }
                }
                let (merged, origins) = levels::merged_settings(&lv);
                let mut config: Self = serde_json::from_value(merged)
                    .context("A setting has a value of the wrong type (`hurl-tools check` shows which one, and where)")?;
                config.inline_origins = origins.into_iter().collect();
                tracing::debug!(levels = ?lv.iter().map(|l| l.dir.display().to_string()).collect::<Vec<_>>(), "settings levels");
                return Ok(config);
            }
        }
        let config_path = match path {
            Some(p) => Some(p.to_path_buf()),
            None => Self::find_config()?,
        };

        match config_path {
            Some(path) => {
                let content = fs::read_to_string(&path)
                    .with_context(|| format!("Failed to read config: {}", path.display()))?;

                if path.extension().is_some_and(|e| e == "json") {
                    jsonc::parse_into(&content)
                        .with_context(|| format!("Failed to parse JSON config: {}", path.display()))
                } else {
                    let toml_value: toml::Value = toml::from_str(&content).with_context(|| {
                        format!("Failed to parse TOML config: {}", path.display())
                    })?;

                    let json_value = toml_to_json(toml_value);
                    serde_json::from_value(json_value).with_context(|| {
                        format!("Failed to convert TOML config: {}", path.display())
                    })
                }
            }
            None => Ok(Self::default()),
        }
    }

    /// Searches for a config file in current and parent directories.
    fn find_config() -> Result<Option<PathBuf>> {
        let mut current = std::env::current_dir()?;
        loop {
            let config_path = current.join(CONFIG_FILE);
            if config_path.exists() {
                return Ok(Some(config_path));
            }
            if !current.pop() {
                break;
            }
        }
        Ok(None)
    }

    /// Applies a named profile's settings to this config.
    fn apply_profile(&mut self, profile_name: &str) -> Result<()> {
        if let Some(profile) = self.profiles.get(profile_name) {
            for (k, v) in &profile.variables {
                self.variables.inline.insert(k.clone(), v.clone());
            }
            if let Some(insecure) = profile.insecure {
                self.http.insecure = insecure;
            }
            if let Some(retry) = profile.retry {
                self.run.retry = retry;
            }
            if let Some(a) = &profile.auth {
                auth::overlay(&mut self.auth, a);
            }
            self.cookies.profile = Some(profile_name.to_string());
        } else {
            anyhow::bail!("Profile '{}' not found", profile_name);
        }
        Ok(())
    }
}

// ============================================================================
// Argument Building
// ============================================================================

/// Argument builder that minimizes allocations.
struct ArgBuilder {
    args: Vec<String>,
}

impl ArgBuilder {
    /// Creates a new argument builder with pre-allocated capacity.
    fn with_capacity(capacity: usize) -> Self {
        Self {
            args: Vec::with_capacity(capacity),
        }
    }

    /// Adds a flag argument (e.g., "--verbose").
    #[inline]
    fn flag(&mut self, flag: &'static str) {
        self.args.push(flag.to_string());
    }

    /// Adds an option with a string value.
    #[inline]
    fn option_str(&mut self, opt: &'static str, value: &str) {
        self.args.push(opt.to_string());
        self.args.push(value.to_string());
    }

    /// Adds an option with a path value.
    #[inline]
    fn option_path(&mut self, opt: &'static str, path: &Path) {
        self.args.push(opt.to_string());
        self.args.push(path.display().to_string());
    }

    /// Adds an option with a numeric value.
    #[inline]
    fn option_num<T: ToString>(&mut self, opt: &'static str, value: T) {
        self.args.push(opt.to_string());
        self.args.push(value.to_string());
    }

    /// Adds multiple values (used for files).
    fn extend_paths(&mut self, paths: &[PathBuf]) {
        for path in paths {
            self.args.push(path.display().to_string());
        }
    }

    /// Consumes the builder and returns the arguments.
    fn build(self) -> Vec<String> {
        self.args
    }
}

/// Builds hurl command-line arguments from config and input files.
///
/// # Performance
///
/// Pre-allocates argument vector with estimated capacity to minimize
/// reallocations during argument building.
/// The proxy that `hurl-tools mcp` routes a run through (`HURL_TOOLS_GATE_PROXY`), if any.
pub fn gate_proxy() -> Option<String> {
    std::env::var(GATE_PROXY_ENV).ok().filter(|v| !v.is_empty())
}

/// Set by `hurl-tools mcp` for the runs it starts: the URL of its gate proxy.
pub const GATE_PROXY_ENV: &str = "HURL_TOOLS_GATE_PROXY";
/// Set by `hurl-tools mcp`: comma-separated methods a hook may not turn a request into.
pub const DENY_METHODS_ENV: &str = "HURL_TOOLS_DENY_METHODS";
/// Set by `hurl-tools mcp` when the project turns scripts off for agent runs.
pub const NO_SCRIPTS_ENV: &str = "HURL_TOOLS_NO_SCRIPTS";
/// Set for each project's run when one command runs files of several projects, to the
/// project's folder: the run is part of a suite, so it prints a summary even for a single
/// file, with the folder in its totals line.
const SUITE_ENV: &str = "HURL_RUNNER_SUITE";
/// Who started the run (`mcp:<client>`), kept in run history.
pub const RUN_ORIGIN_ENV: &str = "HURL_TOOLS_RUN_ORIGIN";

fn build_hurl_args(config: &HurlConfig, files: &[PathBuf]) -> Vec<String> {
    let mut builder = ArgBuilder::with_capacity(ESTIMATED_ARG_COUNT);

    // HTTP options
    if let Some(ref v) = config.http.aws_sigv4 {
        builder.option_str("--aws-sigv4", v);
    }
    if let Some(ref v) = config.http.cacert {
        builder.option_path("--cacert", v);
    }
    if let Some(ref v) = config.http.cert {
        builder.option_str("--cert", v);
    }
    if config.http.compressed {
        builder.flag("--compressed");
    }
    if let Some(v) = config.http.connect_timeout {
        builder.option_num("--connect-timeout", v);
    }
    for v in &config.http.connect_to {
        builder.option_str("--connect-to", v);
    }
    if config.http.digest {
        builder.flag("--digest");
    }
    for header in &config.http.headers {
        builder.option_str("--header", header);
    }
    if let Some(ref v) = config.http.http_version {
        match v.as_str() {
            "1.0" => builder.flag("--http1.0"),
            "1.1" => builder.flag("--http1.1"),
            "2" => builder.flag("--http2"),
            "2-prior-knowledge" => builder.flag("--http2-prior-knowledge"),
            "3" => builder.flag("--http3"),
            _ => {}
        }
    }
    if config.http.insecure {
        builder.flag("--insecure");
    }
    if config.http.ipv4 {
        builder.flag("--ipv4");
    }
    if config.http.ipv6 {
        builder.flag("--ipv6");
    }
    if let Some(ref v) = config.http.key {
        builder.option_path("--key", v);
    }
    if let Some(v) = config.http.limit_rate {
        builder.option_num("--limit-rate", v);
    }
    if config.http.location {
        builder.flag("--location");
    }
    if config.http.location_trusted {
        builder.flag("--location-trusted");
    }
    if let Some(v) = config.http.max_filesize {
        builder.option_num("--max-filesize", v);
    }
    if let Some(v) = config.http.max_redirs {
        builder.option_num("--max-redirs", v);
    }
    if let Some(v) = config.http.max_time {
        builder.option_num("--max-time", v);
    }
    if config.http.negotiate {
        builder.flag("--negotiate");
    }
    for v in &config.http.no_headers {
        builder.option_str("--no-header", v);
    }
    // Runs started by `hurl-tools mcp` go through its gate proxy, which checks every host:
    // the project's own proxy settings are left out so nothing can go around it.
    let gate = gate_proxy();
    if let (Some(ref v), None) = (&config.http.noproxy, &gate) {
        builder.option_str("--noproxy", v);
    }
    if config.http.ntlm {
        builder.flag("--ntlm");
    }
    if config.http.path_as_is {
        builder.flag("--path-as-is");
    }
    if let Some(ref v) = config.http.pinnedpubkey {
        builder.option_str("--pinnedpubkey", v);
    }
    match (&gate, &config.http.proxy) {
        (Some(g), _) => builder.option_str("--proxy", g),
        (None, Some(v)) => builder.option_str("--proxy", v),
        (None, None) => {}
    }
    // Proxy headers (often credentials) are for the project's own proxy, never the gate.
    if gate.is_none() {
        for v in &config.http.proxy_headers {
            builder.option_str("--proxy-header", v);
        }
    }
    for v in &config.http.resolve {
        builder.option_str("--resolve", v);
    }
    if config.http.ssl_no_revoke {
        builder.flag("--ssl-no-revoke");
    }
    if let Some(ref v) = config.http.tls_min {
        builder.option_str("--tls-min", v);
    }
    if let Some(ref v) = config.http.tls_max {
        builder.option_str("--tls-max", v);
    }
    if let Some(ref v) = config.http.unix_socket {
        builder.option_path("--unix-socket", v);
    }
    if let Some(ref v) = config.http.user {
        builder.option_str("--user", v);
    }
    if let Some(ref v) = config.http.user_agent {
        builder.option_str("--user-agent", v);
    }

    // Output options
    if config.output.color {
        builder.flag("--color");
    } else {
        builder.flag("--no-color");
    }
    if let Some(ref v) = config.output.curl_export {
        builder.option_path("--curl", v);
    }
    if config.output.error_format != "short" {
        builder.option_str("--error-format", &config.output.error_format);
    }
    if config.output.include_headers {
        builder.flag("--include");
    }
    if config.output.json {
        builder.flag("--json");
    }
    if config.output.no_output {
        builder.flag("--no-output");
    }
    if config.output.no_pretty {
        builder.flag("--no-pretty");
    } else if config.output.pretty {
        builder.flag("--pretty");
    }
    if let Some(ref v) = config.output.output_file {
        builder.option_path("--output", v);
    }
    if config.output.progress_bar {
        builder.flag("--progress-bar");
    }
    if config.output.very_verbose {
        builder.flag("--very-verbose");
    } else if let Some(ref v) = config.output.verbosity {
        builder.option_str("--verbosity", v);
    } else if config.output.verbose {
        builder.flag("--verbose");
    }
    if config.output.fail_with_body {
        builder.flag("--fail-with-body");
    }

    // Run options
    if config.run.continue_on_error {
        builder.flag("--continue-on-error");
    }
    if config.run.delay > 0 {
        builder.option_num("--delay", config.run.delay);
    }
    if let Some(v) = config.run.from_entry {
        builder.option_num("--from-entry", v);
    }
    if config.run.ignore_asserts {
        builder.flag("--no-assert");
    }
    if config.run.no_jsonpath_coercion {
        builder.flag("--no-jsonpath-coercion");
    }
    if config.run.jobs > 1 {
        builder.option_num("--jobs", config.run.jobs);
    }
    if config.run.parallel {
        builder.flag("--parallel");
    }
    if config.run.repeat != 1 {
        builder.option_num("--repeat", config.run.repeat);
    }
    if config.run.retry != 0 {
        builder.option_num("--retry", config.run.retry);
    }
    if config.run.retry_interval != DEFAULT_RETRY_INTERVAL {
        builder.option_num("--retry-interval", config.run.retry_interval);
    }
    if config.run.test {
        builder.flag("--test");
    }
    if let Some(v) = config.run.to_entry {
        builder.option_num("--to-entry", v);
    }

    // Variables
    for file in &config.variables.files {
        builder.option_path("--variables-file", file);
    }
    for (name, value) in &config.variables.inline {
        if !SPECIAL_VAR_KEYS.contains(&name.as_str()) {
            let value_str = match value {
                serde_json::Value::String(s) => s.clone(),
                serde_json::Value::Number(n) => n.to_string(),
                serde_json::Value::Bool(b) => b.to_string(),
                _ => continue,
            };
            builder.option_str("--variable", &dotenv::variable_arg(name, &value_str));
        }
    }
    for (name, value) in &config.variables.secrets {
        builder.option_str("--secret", &format!("{}={}", name, value));
    }
    if let Some(ref v) = config.variables.secrets_file {
        builder.option_path("--secrets-file", v);
    }

    // Reports
    if let Some(ref v) = config.reports.html {
        builder.option_path("--report-html", v);
    }
    if let Some(ref v) = config.reports.json {
        builder.option_path("--report-json", v);
    }
    if let Some(ref v) = config.reports.junit {
        builder.option_path("--report-junit", v);
    }
    if let Some(ref v) = config.reports.tap {
        builder.option_path("--report-tap", v);
    }

    // Cookies (Hurl refuses cookie files with --no-cookie-store)
    if config.cookies.enabled == Some(false) {
        builder.flag("--no-cookie-store");
    } else {
        if let Some(ref v) = config.cookies.input {
            builder.option_path("--cookie", v);
        }
        if let Some(ref v) = config.cookies.output {
            builder.option_path("--cookie-jar", v);
        }
    }
    if config.cookies.uses_project_jar() {
        let jar = config
            .cookies
            .run_jar
            .clone()
            .unwrap_or_else(|| config.cookies.project_jar());
        if jar.is_file() {
            builder.option_path("--cookie", &jar);
        }
        builder.option_path("--cookie-jar", &jar);
    }

    // Files
    if let Some(ref v) = config.files.root {
        builder.option_path("--file-root", v);
    }

    // Netrc
    if config.netrc.enabled {
        if config.netrc.optional {
            builder.flag("--netrc-optional");
        } else {
            builder.flag("--netrc");
        }
    }
    if let Some(ref v) = config.netrc.file {
        builder.option_path("--netrc-file", v);
    }

    // Add input files
    builder.extend_paths(files);

    builder.build()
}

// ============================================================================
// Entry Detection
// ============================================================================

/// HTTP methods that start an entry.
static HTTP_METHODS: &[&str] = &[
    "GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS", "TRACE", "CONNECT", "LINK",
    "UNLINK", "PURGE", "LOCK", "UNLOCK", "PROPFIND", "VIEW",
];

/// Finds the entry number (1-indexed) that contains the given line number.
///
/// A line in the comment block right above a request (`# @name`, `# @before`, a
/// description) belongs to that request, and so does anything before the first request:
/// `--at-line` must never widen to the whole file. Lines inside a ``` body never start a
/// request. Returns None only for a file without requests.
fn find_entry_at_line(content: &str, line_number: u32) -> Option<u32> {
    let lines: Vec<&str> = content.lines().collect();
    let mut starts: Vec<usize> = Vec::new(); // 1-indexed request lines
    let mut fenced = false;
    for (idx, line) in lines.iter().enumerate() {
        let trimmed = line.trim();
        if trimmed.starts_with("```") {
            fenced = !fenced;
            continue;
        }
        if fenced {
            continue;
        }
        if partial::is_request_line(trimmed) {
            starts.push(idx + 1);
        }
    }
    if starts.is_empty() {
        return None;
    }
    // Lines count from 1; treat 0 as the first line rather than underflow below.
    let line = (line_number as usize).max(1);
    // The next request, when only comment lines lead from this line down to it.
    if let Some(pos) = starts.iter().position(|&s| s > line) {
        let next = starts[pos];
        let comments_only = (line..next).all(|l| {
            lines
                .get(l - 1)
                .is_some_and(|t| t.trim_start().starts_with('#'))
        });
        if comments_only || pos == 0 {
            return Some(pos as u32 + 1);
        }
    }
    Some(starts.iter().filter(|&&s| s <= line).count() as u32)
}

// ============================================================================
// Environment File Discovery
// ============================================================================

/// Discovers the `.env` files of the workspace and project levels above the current
/// directory, lowest precedence first: upper levels before lower ones, and in each level
/// `.env`, `.env.local`, then `.env.<HURL_ENV>`.
fn discover_env_files() -> SmallVec<[PathBuf; 4]> {
    let current_dir = std::env::current_dir().unwrap_or_default();
    let hurl_env = std::env::var("HURL_ENV").ok();
    let lv = levels::levels(&current_dir);
    if !lv.is_empty() {
        return levels::env_files(&lv, hurl_env.as_deref())
            .into_iter()
            .collect();
    }
    let mut env_files = SmallVec::new();
    for pattern in ENV_PATTERNS {
        let path = current_dir.join(pattern);
        if path.exists() {
            env_files.push(path);
        }
    }
    if let Some(env) = hurl_env {
        let env_specific = current_dir.join(format!(".hurl/.env.{}", env));
        if env_specific.exists() {
            env_files.push(env_specific);
        }
    }
    env_files
}

// ============================================================================
// Main Entry Point
// ============================================================================

/// Runs hurl-runner with the process arguments.
pub fn main() -> Result<()> {
    main_with_args(std::env::args_os())
}

/// Runs hurl-runner with `args` (the first item is the program name).
pub fn main_with_args<I, T>(args: I) -> Result<()>
where
    I: IntoIterator<Item = T>,
    T: Into<std::ffi::OsString> + Clone,
{
    let args = Args::parse_from(args);

    // Handle subcommands
    if let Some(command) = args.command {
        return match command {
            Command::Run(run_args) => run_hurl(run_args),
        };
    }

    // Handle direct file arguments (default run mode)
    // If no arguments at all, still try run_hurl — glob patterns from config may provide files
    let run_args = args.run.unwrap_or_else(|| RunArgs {
        files: Vec::new(),
        folders: Vec::new(),
        config: None,
        profile: None,
        output: None,
        format: "text".to_string(),
        verbose: false,
        at_line: None,
        to_line: None,
        from_line: None,
        cache_captures: false,
        cache_file: None,
        no_color: false,
        secret: Vec::new(),
        variable: Vec::new(),
        secrets_file: None,
        json: false,
        log_level: None,
        trace: None,
    });
    run_hurl(run_args)
}

fn run_hurl(mut args: RunArgs) -> Result<()> {
    logging::init(args.log_level.as_deref());
    expand_folders(&mut args)?;
    if args.config.is_none() && !args.files.is_empty() {
        // Each file runs in its own project: the nearest folder with .hurl/ above it.
        let cwd = std::env::current_dir().unwrap_or_default();
        let groups = project_groups(&args.files, &cwd);
        if groups.len() > 1 {
            return run_per_project(&args, groups);
        }
        if let Some((root, _)) = groups.into_iter().next().filter(|(r, _)| *r != cwd) {
            let abs = |p: &mut PathBuf| {
                if p.is_relative() {
                    *p = cwd.join(&*p);
                }
            };
            args.files.iter_mut().for_each(abs);
            [
                &mut args.cache_file,
                &mut args.output,
                &mut args.secrets_file,
                &mut args.trace,
            ]
            .into_iter()
            .flatten()
            .for_each(abs);
            tracing::debug!(project = %root.display(), "running in the files' project");
            std::env::set_current_dir(&root)
                .with_context(|| format!("entering the project {}", root.display()))?;
        }
    }
    let mut config = HurlConfig::load(args.config.as_deref())
        .context("loading the project settings (.hurl/settings.json)")?;
    tracing::debug!(config = ?args.config, cwd = %std::env::current_dir().unwrap_or_default().display(), "settings loaded");

    // Discover and add .env files
    let discovered_env_files = discover_env_files();
    // Env files first, in order (Hurl lets a later variables file win), then the files
    // settings name.
    config
        .variables
        .files
        .retain(|f| !discovered_env_files.contains(f));
    let named = std::mem::take(&mut config.variables.files);
    config.variables.files = discovered_env_files.iter().cloned().chain(named).collect();

    // What earlier runs with the same profile captured
    let cache_file = args.cache_file.clone().unwrap_or_else(|| {
        let root = std::env::current_dir().unwrap_or_default();
        capture_file(&root, args.profile.as_deref())
    });
    if cache_file.exists() && !config.variables.files.contains(&cache_file) {
        // Insert cache file right after discovered env files, before inline vars
        let insert_pos = config
            .variables
            .files
            .iter()
            .rposition(|f| discovered_env_files.contains(f))
            .map(|i| i + 1)
            .unwrap_or(config.variables.files.len());
        config
            .variables
            .files
            .insert(insert_pos, cache_file.clone());
    }

    // The nearest level wins: a value in a project's .env beats a workspace's settings.
    shadow_inline_by_nearer_env(&mut config, &discovered_env_files);

    // Apply profile if specified
    if let Some(ref profile) = args.profile {
        config
            .apply_profile(profile)
            .with_context(|| format!("applying profile {profile:?}"))?;
        tracing::debug!(profile, "profile applied");
    }
    for v in &args.variable {
        let (name, value) = v
            .split_once('=')
            .with_context(|| format!("--variable {v:?}: expected NAME=VALUE"))?;
        config
            .variables
            .inline
            .insert(name.trim().to_string(), Value::String(value.to_string()));
    }

    // --output in the --format asked for.
    if let Some(out) = args.output.clone() {
        match args.format.as_str() {
            "html" => config.reports.html = Some(out),
            "junit" => config.reports.junit = Some(out),
            "tap" => config.reports.tap = Some(out),
            // The results document, written at the end of the run.
            "json" => {}
            _ => config.output.output_file = Some(out),
        }
    }

    // Override verbose from CLI
    if args.verbose {
        config.output.verbose = true;
    }

    // Override color from CLI
    // Like Hurl: no color when asked (`--no-color`, `NO_COLOR`) or when standard error
    // isn't a terminal (a pipe, a file, an editor reading the output).
    if args.no_color
        || std::env::var_os("NO_COLOR").is_some_and(|v| !v.is_empty())
        || !std::io::IsTerminal::is_terminal(&std::io::stderr())
    {
        config.output.color = false;
    }

    // Merge CLI --secret values into config
    for secret in &args.secret {
        if let Some(eq_pos) = secret.find('=') {
            let name = secret[..eq_pos].to_string();
            let value = secret[eq_pos + 1..].to_string();
            config.variables.secrets.insert(name, value);
        }
    }

    // Override secrets_file from CLI
    if args.secrets_file.is_some() {
        config.variables.secrets_file = args.secrets_file.clone();
    }

    // Auth: credentials read, OAuth 2 tokens cached, refreshed or fetched, before any
    // request runs. Every value it sends is a secret, so it is masked like the others.
    prepare_auth(&mut config, &args).context("setting up auth (.hurl/settings.json \"auth\")")?;

    // A secrets file can supply anything, so only warn without one.
    if config.variables.secrets_file.is_none() {
        let missing =
            missing_required_secrets(&config.variables, |k| std::env::var_os(k).is_some());
        if !missing.is_empty() {
            logging::warn_user(&format!(
                "required secrets not set: {}. Set them in the editor (Hurl: Set Secret) or as HURL_SECRET_<name>.",
                missing.join(", ")
            ));
        }
    }

    // A project that names no patterns runs every file it has.
    if config.files.patterns.is_empty() && Path::new(".hurl").is_dir() {
        config.files.patterns.push("**/*.hurl".to_string());
    }

    // Resolve glob patterns from config when no explicit files given on CLI
    if args.files.is_empty() && !config.files.patterns.is_empty() {
        let root = config
            .files
            .root
            .as_deref()
            .unwrap_or_else(|| Path::new("."));

        let patterns: Vec<&str> = config.files.patterns.iter().map(|s| s.as_str()).collect();
        let walker = globwalk::GlobWalkerBuilder::from_patterns(root, &patterns)
            .build()
            .context("Invalid glob patterns in files.patterns")?;

        for entry in walker.filter_map(|e| e.ok()) {
            // Only files: `.hurl/` itself and run history folders (`history/x.hurl/`)
            // match `*.hurl` too. Nothing under `.hurl/` is a request of the project.
            let in_hurl_dir = entry
                .path()
                .strip_prefix(root)
                .unwrap_or(entry.path())
                .components()
                .any(|c| c.as_os_str() == ".hurl");
            if !entry.file_type().is_file() || in_hurl_dir {
                continue;
            }
            // Library files are run by hooks (`hurl.run`), not on their own.
            if !is_library_file(entry.path()) {
                // `./odata/crud.hurl` as `odata/crud.hurl` in messages and reports.
                let path = entry.path();
                args.files
                    .push(path.strip_prefix(".").unwrap_or(path).to_path_buf());
            }
        }
        // So are helpers that a hook runs with `hurl.run(file, { vars })`.
        let cwd = std::env::current_dir().unwrap_or_default();
        let helpers = called_helpers(&args.files, &cwd);
        args.files.retain(|f| !helpers.contains(&absolute(f, &cwd)));

        // Sort for deterministic ordering
        args.files.sort();

        if args.files.is_empty() {
            anyhow::bail!(
                "No files found matching patterns {:?} in {}",
                config.files.patterns,
                root.display()
            );
        }

        // Files of nested projects run in their own project, as when they are named on
        // the command line: with that project's settings, .env, scripts and auth.
        if args.config.is_none() {
            let groups = project_groups(&args.files, &cwd);
            if groups.iter().any(|(r, _)| *r != cwd) {
                return run_per_project(&args, groups);
            }
        }
    }

    // If still no files, bail
    if args.files.is_empty() {
        anyhow::bail!("No input files provided. Name .hurl files or a folder, or run this in a folder with a Hurl project (.hurl/).");
    }

    // Handle --at-line: find the entry at the given line and run only that entry
    if let Some(line_number) = args.at_line {
        if let Some(file) = args.files.first() {
            let content = fs::read_to_string(file).with_context(|| {
                format!("Failed to read file for line detection: {}", file.display())
            })?;
            if let Some(entry_num) = find_entry_at_line(&content, line_number) {
                config.run.from_entry = Some(entry_num);
                config.run.to_entry = Some(entry_num);
            }
        }
    }

    // Handle --to-line: run from the start through the entry at the given line
    if let Some(line_number) = args.to_line {
        if let Some(file) = args.files.first() {
            let content = fs::read_to_string(file).with_context(|| {
                format!("Failed to read file for line detection: {}", file.display())
            })?;
            if let Some(entry_num) = find_entry_at_line(&content, line_number) {
                config.run.from_entry = None;
                config.run.to_entry = Some(entry_num);
            }
        }
    }

    // Handle --from-line: run from the entry at the given line to the end (or to --to-line)
    if let Some(line_number) = args.from_line {
        if let Some(file) = args.files.first() {
            let content = fs::read_to_string(file).with_context(|| {
                format!("Failed to read file for line detection: {}", file.display())
            })?;
            if let Some(entry_num) = find_entry_at_line(&content, line_number) {
                config.run.from_entry = Some(entry_num);
                if args.to_line.is_none() {
                    config.run.to_entry = None;
                }
            }
        }
    }

    // Some requests of a file: a broken one among the others doesn't stop them.
    if args.at_line.or(args.to_line).or(args.from_line).is_some() {
        if let Some((file, content)) = args
            .files
            .first()
            .and_then(|f| Some((f, fs::read_to_string(f).ok()?)))
        {
            let from = config.run.from_entry.unwrap_or(1);
            let to = config.run.to_entry.unwrap_or(u32::MAX);
            let at = args.at_line.or(args.to_line).map(|l| l as usize);
            if let Some(p) = partial::without_broken(&content, from, to, at) {
                eprintln!("{}", partial::note(file, &p.left_out));
                partial::use_text(file, p.text);
            }
        }
    }

    tracing::debug!(env_files = ?config.variables.files, files = ?args.files, from_entry = ?config.run.from_entry, to_entry = ?config.run.to_entry, "run planned");
    if std::env::var("HURL_RUNNER_DEBUG").is_ok() {
        eprintln!("Loaded env files: {:?}", config.variables.files);
    }

    // Always run with --report-json to capture assertion results
    run_hurl_with_report(args, config, &cache_file)
}

/// What `hurl-tools auth` does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthAction {
    /// Method, where it is set, token state (reads the cache only).
    Status,
    /// Get a token now: sign in in the browser or with a device code if the flow needs it.
    Login,
    /// Get a new token even if the cached one is still valid.
    Refresh,
    /// Forget the cached token.
    Logout,
    /// The cached token's JWT header and claims (never the token).
    Claims,
}

/// `hurl-tools auth <action>` for the project at `root` (default: the nearest folder with
/// `.hurl/`). With `json`, prints one JSON document (and sign-in steps as JSON lines).
pub fn auth_command(
    action: AuthAction,
    root: Option<&Path>,
    profile: Option<&str>,
    json: bool,
) -> Result<i32> {
    let cwd = std::env::current_dir().unwrap_or_default();
    let root = match root {
        Some(r) => absolute(r, &cwd),
        None => cwd
            .ancestors()
            .find(|d| is_project_dir(d))
            .map(Path::to_path_buf)
            .unwrap_or_else(|| cwd.clone()),
    };
    std::env::set_current_dir(&root)
        .with_context(|| format!("entering the project {}", root.display()))?;
    let mut config = HurlConfig::load(None).context("loading .hurl/settings.json")?;
    let env_files = discover_env_files();
    config.variables.files.retain(|f| !env_files.contains(f));
    let named = std::mem::take(&mut config.variables.files);
    config.variables.files = env_files.iter().cloned().chain(named).collect();
    let cache = capture_file(&root, profile);
    if cache.exists() {
        config.variables.files.push(cache);
    }
    shadow_inline_by_nearer_env(&mut config, &env_files);
    if let Some(p) = profile {
        config.apply_profile(p)?;
    }
    let cfg = auth::AuthConfig::from_value(&config.auth)?;
    let (_, defined_in) = auth::load(&root, profile).unwrap_or((None, None));
    let cx = auth::AuthContext {
        resolver: auth_resolver(&config),
        cache_root: auth::cache_root(&root),
        http: auth_http(&config),
        interaction: if json {
            auth::Interaction::Json
        } else {
            auth::Interaction::Terminal
        },
        profile: profile.map(String::from),
        force_refresh: action == AuthAction::Refresh,
    };
    let print = |v: &Value| {
        if json {
            println!("{}", serde_json::json!({"event": "result", "result": v}));
        } else {
            println!("{}", serde_json::to_string_pretty(v).unwrap_or_default());
        }
    };
    let Some(cfg) = cfg else {
        if action == AuthAction::Status {
            print(&auth::status(None, &cx, None));
            return Ok(0);
        }
        anyhow::bail!("this project has no \"auth\" in .hurl/settings.json");
    };
    match action {
        AuthAction::Status => print(&auth::status(Some(&cfg), &cx, defined_in.as_deref())),
        AuthAction::Logout => {
            let had = auth::clear(&cfg, &cx);
            print(&serde_json::json!({"cleared": had}));
        }
        AuthAction::Login | AuthAction::Refresh => {
            if cfg.method() == "oauth2" {
                auth::oauth2_token(&cfg, &cx)?;
            } else {
                // Other methods have no sign-in: check that their credentials resolve.
                auth::prepare(&cfg, &cx)?;
            }
            print(&auth::status(Some(&cfg), &cx, defined_in.as_deref()));
        }
        AuthAction::Claims => {
            let token = if cfg.method() == "oauth2" {
                auth::read_cached(&auth::cache_file(&cfg, &cx.resolver, &cx.cache_root))
                    .map(|t| t.access_token)
            } else {
                auth::prepare(&cfg, &cx)?.token.map(|t| t.access_token)
            };
            let Some(token) = token else {
                anyhow::bail!("not signed in: no token yet");
            };
            match auth::decode_jwt(&token) {
                Some(j) => print(&j),
                None => print(&serde_json::json!({"opaque": true})),
            }
        }
    }
    Ok(0)
}

/// Reads the settings' `auth` and gets it ready for requests ([`auth::prepare`]).
fn prepare_auth(config: &mut HurlConfig, args: &RunArgs) -> Result<()> {
    let Some(cfg) = auth::AuthConfig::from_value(&config.auth)? else {
        return Ok(());
    };
    let cwd = std::env::current_dir().unwrap_or_default();
    let interactive = !args.json
        && std::env::var_os("CI").is_none()
        && std::io::IsTerminal::is_terminal(&std::io::stdin())
        && std::io::IsTerminal::is_terminal(&std::io::stderr());
    let cx = auth::AuthContext {
        resolver: auth_resolver(config),
        cache_root: auth::cache_root(&cwd),
        http: auth_http(config),
        interaction: if interactive {
            auth::Interaction::Terminal
        } else {
            auth::Interaction::Never
        },
        profile: args.profile.clone(),
        force_refresh: false,
    };
    let applied = auth::prepare(&cfg, &cx)?;
    tracing::debug!(method = %applied.method, "auth ready");
    config.variables.secrets.extend(applied.secrets.clone());
    config.auth_applied = Some(applied);
    Ok(())
}

/// What auth credentials read `{{variables}}` and secrets from: the run's variables
/// (environment, env files, settings and profile), then its secrets.
fn auth_resolver(config: &HurlConfig) -> auth::Resolver {
    let text = |v: &Value| match v {
        Value::String(s) => Some(s.clone()),
        Value::Number(n) => Some(n.to_string()),
        Value::Bool(b) => Some(b.to_string()),
        _ => None,
    };
    let mut vars: BTreeMap<String, String> = BTreeMap::new();
    for (k, v) in hooks::env_variables()
        .into_iter()
        .chain(hooks::read_dotenv_files(&config.variables.files))
    {
        if let Some(t) = text(&v) {
            vars.insert(k, t);
        }
    }
    for (k, v) in &config.variables.inline {
        if let Some(t) = text(v) {
            vars.insert(k.clone(), t);
        }
    }
    auth::Resolver::new(vars, secret_values(config))
}

/// The run's proxy, CA and certificate settings, for token requests.
fn auth_http(config: &HurlConfig) -> auth::HttpOpts {
    // Under `hurl-tools mcp`, token requests go through its gate like the run's requests
    // (the gate chains to the project's proxy itself).
    let gate = gate_proxy();
    auth::HttpOpts {
        proxy: gate.clone().or_else(|| config.http.proxy.clone()),
        // Empty, not unset: libcurl would otherwise read NO_PROXY from the environment.
        noproxy: if gate.is_some() {
            Some(String::new())
        } else {
            config.http.noproxy.clone()
        },
        cacert: config.http.cacert.clone(),
        insecure: config.http.insecure,
        cert: config.http.cert.clone(),
        key: config.http.key.as_ref().map(|k| k.display().to_string()),
        timeout: config.http.max_time.map(std::time::Duration::from_secs),
    }
}

/// Creates a folder for what runs leave behind (responses, cookies), kept out of git even in
/// a project whose `.gitignore` doesn't name it: these files can hold tokens.
pub(crate) fn create_private_dir(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let ignore = dir.join(".gitignore");
    if !ignore.exists() {
        fs::write(ignore, "*\n")?;
    }
    Ok(())
}

/// What a run takes from a project's settings and profile besides its variables, for the
/// debugger, which sends a file's requests itself.
pub struct SessionSettings {
    /// Hurl arguments: `http`, `netrc`, `files` and `run` options, secrets and cookies.
    pub args: Vec<String>,
    /// Secrets by name: the settings' own and `HURL_SECRET_<name>`.
    pub secrets: BTreeMap<String, String>,
    /// Names defined by `variables.secretsFile`, which Hurl reads itself.
    pub secrets_file_names: Vec<String>,
    /// How sign-in requests are sent (proxy, certificates).
    pub http: auth::HttpOpts,
    /// `run.continueOnError`: a failed assert doesn't stop the file.
    pub continue_on_error: bool,
}

/// Reads [`SessionSettings`] for the project at `root`. Makes `root` the current folder, as
/// runs do, because settings name files (certificates, a secrets file) relative to it.
/// Cookies start from the project's jar and are kept in `scratch`, never written back.
/// Options about output, reports and which requests run don't apply to a session.
pub fn session_settings(
    root: &Path,
    profile: Option<&str>,
    insecure: bool,
    scratch: &Path,
) -> Result<SessionSettings> {
    std::env::set_current_dir(root)
        .with_context(|| format!("entering the project {}", root.display()))?;
    let mut config =
        HurlConfig::load(None).context("loading the project settings (.hurl/settings.json)")?;
    if let Some(p) = profile {
        config.apply_profile(p)?;
    }
    config.http.insecure |= insecure;
    config.output = OutputConfig {
        color: false,
        progress_bar: false,
        ..OutputConfig::default()
    };
    config.reports = ReportsConfig::default();
    config.run = RunConfig {
        from_entry: None,
        to_entry: None,
        jobs: 1,
        parallel: false,
        repeat: 1,
        test: false,
        ..config.run
    };
    // The debugger has its own reading of these, with the launch configuration's on top.
    config.variables.files.clear();
    config.variables.inline.clear();
    if config.cookies.uses_project_jar() {
        let jar = scratch.join("cookies.txt");
        let project_jar = config.cookies.project_jar();
        let known = cookie_jar::without_redacted(cookie_jar::read(&project_jar));
        fs::write(&jar, cookie_jar::serialize(&known))
            .context("copying the project's cookie jar")?;
        runlog::load_origins(&project_jar);
        config.cookies.run_jar = Some(jar);
    } else {
        config.cookies.output = None;
    }
    let secrets_file_names = config
        .variables
        .secrets_file
        .iter()
        .flat_map(|f| hooks::read_dotenv_files(std::slice::from_ref(f)).into_keys())
        .collect();
    Ok(SessionSettings {
        args: build_hurl_args(&config, &[]),
        secrets: secret_values(&config),
        secrets_file_names,
        http: auth_http(&config),
        continue_on_error: config.run.continue_on_error,
    })
}

/// Drops inline settings variables that a nearer level's env file also defines.
///
/// Hurl lets `--variable` (settings) win over `--variables-file` (.env), which is right
/// within one level but wrong across levels: a project's own `.env` must win over the
/// workspace's settings, as every other value does ("nearest wins").
fn shadow_inline_by_nearer_env(config: &mut HurlConfig, env_files: &[PathBuf]) {
    for name in levels::shadowed_inline(&config.inline_origins, env_files) {
        tracing::debug!(variable = %name, "a nearer level's .env overrides the workspace settings");
        config.variables.inline.remove(&name);
        config.inline_origins.remove(&name);
    }
}

fn absolute(file: &Path, cwd: &Path) -> PathBuf {
    let abs = if file.is_absolute() {
        file.to_path_buf()
    } else {
        cwd.join(file)
    };
    abs.canonicalize().unwrap_or(abs)
}

static HOOK_COMMENT: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"(?m)^\s*#\s*@(?:before|after|onError)\s+(\S+)").unwrap());
static HURL_RUN_CALL: Lazy<Regex> =
    Lazy::new(|| Regex::new(r#"\bhurl\.run\(\s*["'`]([^"'`]+)["'`]"#).unwrap());
static RUN_CALL_VARS: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^[^)]*?\bvars\s*:\s*\{([^}]*)\}").unwrap());

/// The variable names a `hurl.run(target, { vars: { a, b: 1 } })` call passes, from the
/// text right after the target.
fn run_call_vars(after: &str) -> Vec<String> {
    let head: String = after.chars().take(400).collect();
    RUN_CALL_VARS
        .captures(&head)
        .map(|c| {
            c[1].split(',')
                .map(|p| {
                    p.split(':')
                        .next()
                        .unwrap_or("")
                        .trim()
                        .trim_matches(|ch| ch == '"' || ch == '\'' || ch == '`')
                        .to_string()
                })
                .filter(|k| !k.is_empty())
                .collect()
        })
        .unwrap_or_default()
}

/// Helper files among `files`: ones a hook runs with `hurl.run(file, { vars })` and that
/// read one of the variables passed in. They get their inputs from the caller, so a run
/// of the whole project leaves them out, like `_x.hurl` and `# @library` files. Returned
/// as absolute, canonical paths.
pub fn called_helpers(files: &[PathBuf], cwd: &Path) -> std::collections::HashSet<PathBuf> {
    let known: std::collections::HashSet<PathBuf> =
        files.iter().map(|f| absolute(f, cwd)).collect();
    let mut helpers = std::collections::HashSet::new();
    let mut scripts: HashMap<(PathBuf, String), Option<String>> = HashMap::new();
    for caller in &known {
        let Ok(text) = fs::read_to_string(caller) else {
            continue;
        };
        let root = file_project(caller, cwd);
        let dirs: Vec<PathBuf> = std::iter::once(root.join(".hurl/scripts"))
            .chain(levels::inherited_script_dirs(&root))
            .collect();
        for hook in HOOK_COMMENT.captures_iter(&text) {
            let name = hook[1].trim_start_matches("./");
            let name = name.strip_prefix("scripts/").unwrap_or(name).to_string();
            let source = scripts
                .entry((root.clone(), name.clone()))
                .or_insert_with(|| {
                    dirs.iter()
                        .find_map(|d| fs::read_to_string(d.join(&name)).ok())
                })
                .clone();
            let Some(source) = source else {
                continue;
            };
            for call in HURL_RUN_CALL.captures_iter(&source) {
                let end = call.get(0).map_or(0, |m| m.end());
                let passed = run_call_vars(&source[end..]);
                if passed.is_empty() {
                    continue;
                }
                let dir = caller.parent().unwrap_or(&root);
                let Some(target) = [dir.join(&call[1]), root.join(&call[1])]
                    .iter()
                    .map(|p| p.canonicalize().unwrap_or_else(|_| p.clone()))
                    .find(|p| known.contains(p))
                else {
                    continue;
                };
                if &target == caller {
                    continue;
                }
                let body = fs::read_to_string(&target).unwrap_or_default();
                let reads = passed.iter().any(|v| {
                    Regex::new(&format!(r"\{{\{{\s*{}\s*\}}\}}", regex::escape(v)))
                        .is_ok_and(|re| re.is_match(&body))
                });
                if reads {
                    helpers.insert(target);
                }
            }
        }
    }
    helpers
}

/// A file of requests for `hurl.run()`, not a test: its name starts with `_`, or a
/// `# @library` comment comes before its first request.
pub fn is_library_file(file: &Path) -> bool {
    if file
        .file_name()
        .is_some_and(|n| n.to_string_lossy().starts_with('_'))
    {
        return true;
    }
    let Ok(text) = fs::read_to_string(file) else {
        return false;
    };
    for line in text.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix('#') {
            if rest.trim_start().starts_with("@library") {
                return true;
            }
        } else if !line.is_empty() {
            return false;
        }
    }
    false
}

/// Replaces the folders among `args.files` with the tests in them, so they run like files
/// named one by one: in their own project and with their hooks. As in a run of the whole
/// project, helper files and what is under `.hurl/` stay out, unless named themselves.
fn expand_folders(args: &mut RunArgs) -> Result<()> {
    if !args.files.iter().any(|f| f.is_dir()) {
        return Ok(());
    }
    let mut named = Vec::new();
    let mut found = Vec::new();
    for f in std::mem::take(&mut args.files) {
        if f.is_dir() {
            let mut inside = Vec::new();
            hurl_files_in(&f, &mut inside)
                .with_context(|| format!("reading the folder {}", f.display()))?;
            inside.sort();
            args.files.extend(inside.iter().cloned());
            found.extend(inside);
            args.folders.push(f);
        } else {
            named.push(f.clone());
            args.files.push(f);
        }
    }
    let cwd = std::env::current_dir().unwrap_or_default();
    let named: std::collections::HashSet<PathBuf> =
        named.iter().map(|f| absolute(f, &cwd)).collect();
    let helpers = called_helpers(&found, &cwd);
    let mut seen = std::collections::HashSet::new();
    args.files.retain(|f| {
        let abs = absolute(f, &cwd);
        (named.contains(&abs) || !(is_library_file(f) || helpers.contains(&abs)))
            && seen.insert(abs)
    });
    if args.files.is_empty() {
        let folders: Vec<String> = args
            .folders
            .iter()
            .map(|f| f.display().to_string())
            .collect();
        anyhow::bail!("No .hurl files to run in {}", folders.join(", "));
    }
    Ok(())
}

/// The `.hurl` files in `dir` and its subfolders, except `.hurl/` ones. Links to folders
/// are not followed, so a link to a folder above can't loop.
fn hurl_files_in(dir: &Path, files: &mut Vec<PathBuf>) -> std::io::Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        if entry.file_type()?.is_dir() {
            if entry.file_name() != ".hurl" {
                hurl_files_in(&path, files)?;
            }
        } else if path.extension().is_some_and(|e| e == "hurl") && path.is_file() {
            // `./users.hurl` as `users.hurl` in messages and reports.
            files.push(path.strip_prefix(".").unwrap_or(&path).to_path_buf());
        }
    }
    Ok(())
}

/// The folder with `.hurl/` nearest above `file` (`cwd` when there is none).
fn file_project(file: &Path, cwd: &Path) -> PathBuf {
    let abs = if file.is_absolute() {
        file.to_path_buf()
    } else {
        cwd.join(file)
    };
    abs.ancestors()
        .skip(1)
        .find(|d| is_project_dir(d))
        .map(Path::to_path_buf)
        .unwrap_or_else(|| cwd.to_path_buf())
}

/// `files` grouped by project, in the order the projects first appear.
fn project_groups(files: &[PathBuf], cwd: &Path) -> Vec<(PathBuf, Vec<PathBuf>)> {
    let mut groups: Vec<(PathBuf, Vec<PathBuf>)> = Vec::new();
    for f in files {
        let root = file_project(f, cwd);
        match groups.iter_mut().find(|(r, _)| *r == root) {
            Some((_, list)) => list.push(f.clone()),
            None => groups.push((root, vec![f.clone()])),
        }
    }
    groups
}

/// Files of several projects: each project runs in its own process from its folder, with
/// the same options. With `--json` the results are merged into one document.
fn run_per_project(args: &RunArgs, groups: Vec<(PathBuf, Vec<PathBuf>)>) -> Result<()> {
    let cwd = std::env::current_dir().unwrap_or_default();
    let given: Vec<std::ffi::OsString> = args
        .files
        .iter()
        .chain(&args.folders)
        .map(|f| f.clone().into_os_string())
        .collect();
    // The original command line without its files, then each group's files.
    let mut argv = std::env::args_os();
    let program = argv.next().unwrap_or_default();
    let mut options: Vec<std::ffi::OsString> = Vec::new();
    // Paths given to options are relative to where the command ran, not to each project.
    const PATH_OPTIONS: [&str; 5] = [
        "-o",
        "--output",
        "--trace",
        "--cache-file",
        "--secrets-file",
    ];
    // The value of any other option may be spelled like a file or folder that was given
    // (`--profile staging staging`).
    const VALUE_OPTIONS: [&str; 12] = [
        "-c",
        "--config",
        "-p",
        "--profile",
        "-f",
        "--format",
        "--at-line",
        "--to-line",
        "--from-line",
        "--secret",
        "--variable",
        "--log-level",
    ];
    let mut path_next = false;
    let mut value_next = false;
    for a in argv {
        let text = a.to_string_lossy().into_owned();
        if path_next {
            options.push(cwd.join(&a).into_os_string());
            path_next = false;
        } else if value_next {
            options.push(a);
            value_next = false;
        } else if given.contains(&a) {
            continue;
        } else if VALUE_OPTIONS.contains(&text.as_str()) {
            options.push(a);
            value_next = true;
        } else if PATH_OPTIONS.contains(&text.as_str()) {
            options.push(a);
            path_next = true;
        } else if let Some((flag, value)) = text
            .split_once('=')
            .filter(|(f, _)| PATH_OPTIONS.contains(f))
        {
            options.push(format!("{flag}={}", cwd.join(value).display()).into());
        } else {
            options.push(a);
        }
    }
    // Hurl adds each project's results to the same JUnit, TAP or HTML report. The JSON
    // results document and the trace are ours: each project writes its own part, and the
    // parts are merged below.
    let json_out = args
        .output
        .as_ref()
        .filter(|_| args.format == "json")
        .map(|o| cwd.join(o));
    let trace_out = args.trace.as_ref().map(|t| cwd.join(t));
    let parts = tempfile::tempdir().context("creating a folder for the results")?;
    let mut code = 0;
    let mut files = Vec::new();
    let mut traces: Vec<Value> = Vec::new();
    for (n, (root, list)) in groups.into_iter().enumerate() {
        let json_part = parts.path().join(format!("{n}.json"));
        let trace_part = parts.path().join(format!("{n}.trace.json"));
        let swaps: Vec<(&PathBuf, &PathBuf)> = [(&json_out, &json_part), (&trace_out, &trace_part)]
            .into_iter()
            .filter_map(|(out, part)| out.as_ref().map(|o| (o, part)))
            .collect();
        let options: Vec<std::ffi::OsString> = options
            .iter()
            .map(|o| swap_path_option(o, &swaps))
            .collect();
        tracing::info!(project = %root.display(), files = list.len(), "running a project");
        let mut cmd = std::process::Command::new(
            std::env::current_exe().unwrap_or_else(|_| program.clone().into()),
        );
        cmd.args(&options)
            .env(
                SUITE_ENV,
                root.strip_prefix(&cwd)
                    .unwrap_or(&root)
                    .display()
                    .to_string(),
            )
            .args(list.iter().map(|f| {
                if f.is_relative() {
                    cwd.join(f)
                } else {
                    f.clone()
                }
            }))
            .current_dir(&root);
        let status_code = if args.json {
            let out = cmd
                .stderr(std::process::Stdio::inherit())
                .output()
                .with_context(|| format!("running the project {}", root.display()))?;
            if let Ok(doc) = serde_json::from_slice::<Value>(&out.stdout) {
                files.extend(doc["files"].as_array().cloned().unwrap_or_default());
            }
            out.status.code().unwrap_or(3)
        } else {
            cmd.status()
                .with_context(|| format!("running the project {}", root.display()))?
                .code()
                .unwrap_or(3)
        };
        if code == 0 || (code == 4 && status_code != 0) {
            code = status_code;
        }
        let read =
            |p: &Path| -> Option<Value> { serde_json::from_str(&fs::read_to_string(p).ok()?).ok() };
        // With --json too, the files came with its output above.
        if json_out.is_some() && !args.json {
            if let Some(doc) = read(&json_part) {
                files.extend(doc["files"].as_array().cloned().unwrap_or_default());
            }
        }
        if trace_out.is_some() {
            traces.extend(read(&trace_part));
        }
    }
    let results =
        serde_json::json!({"version": JSON_RESULTS_VERSION, "exitCode": code, "files": files});
    if let Some(out) = &json_out {
        fs::write(out, serde_json::to_string_pretty(&results)? + "\n")
            .with_context(|| format!("writing the results to {}", out.display()))?;
    }
    if let Some(out) = &trace_out {
        let merged = trace::merge(&traces, code);
        fs::write(out, serde_json::to_string_pretty(&merged)? + "\n")
            .with_context(|| format!("writing the trace to {}", out.display()))?;
    }
    if args.json {
        println!("{results}");
    }
    std::process::exit(code);
}

/// `option` with a path in `swaps` replaced by its stand-in, as `--trace <path>` or
/// `--trace=<path>`.
fn swap_path_option(
    option: &std::ffi::OsStr,
    swaps: &[(&PathBuf, &PathBuf)],
) -> std::ffi::OsString {
    for (from, to) in swaps {
        if Path::new(option) == from.as_path() {
            return to.as_os_str().to_os_string();
        }
        let text = option.to_string_lossy();
        if let Some((flag, value)) = text.split_once('=') {
            if Path::new(value) == from.as_path() {
                return format!("{flag}={}", to.display()).into();
            }
        }
    }
    option.to_os_string()
}

/// Runs hurl with --report-json to capture assertion results and optionally variables.
fn run_hurl_with_report(
    args: RunArgs,
    mut config: HurlConfig,
    env_cache_file: &Path,
) -> Result<()> {
    // A fresh private folder for Hurl's report (response bodies can hold tokens). It is
    // removed when the run ends, also on an error.
    let report = tempfile::Builder::new()
        .prefix("hurl-runner-")
        .tempdir()
        .context("creating the run's report folder")?;
    let report_dir = report.path().to_path_buf();
    let started = std::time::Instant::now();
    // A suite in the terminal (several files, a folder, or part of a multi-project run): a
    // line per file and totals, like `hurl --test`, instead of the last response body.
    let summarize =
        (args.files.len() > 1 || !args.folders.is_empty() || std::env::var_os(SUITE_ENV).is_some())
            && !args.json
            && !config.run.test
            && config.output.output_file.is_none();
    if summarize {
        config.output.no_output = true;
    }
    trace::event(
        "run.start",
        "",
        None,
        None,
        serde_json::json!({"files": args.files, "profile": args.profile}),
    );

    // The project's cookie jar exists before the run, so every request (also when hooks run
    // them one by one) reads what the previous ones set, and Hurl can write it at the end.
    let project_jar = config.cookies.project_jar();
    if config.cookies.uses_project_jar() && !project_jar.exists() {
        let _ = create_private_dir(Path::new(".hurl/cache"));
        let _ = fs::write(&project_jar, "# Netscape HTTP Cookie File\n");
    }
    // Hurl writes the run's cookies to a copy; the changes go back into the project's jar
    // when the run ends, under a lock, so concurrent runs keep each other's cookies.
    let jar_before = if config.cookies.uses_project_jar() {
        let copy = report_dir.join("cookies.txt");
        let before = cookie_jar::read(&project_jar);
        let sent = cookie_jar::without_redacted(before.clone());
        fs::write(&copy, cookie_jar::serialize(&sent))
            .context("copying the project's cookie jar")?;
        config.cookies.run_jar = Some(copy);
        runlog::load_origins(&project_jar);
        Some(before)
    } else {
        None
    };
    // A value with a line break in a header would add headers of its own (header
    // injection). HTTP forbids it, and clients such as fetch refuse it: so does the runner.
    {
        let mut known = hooks::env_variables();
        known.extend(
            config
                .variables
                .inline
                .iter()
                .map(|(k, v)| (k.clone(), v.clone())),
        );
        known.extend(
            secret_values(&config)
                .into_iter()
                .map(|(k, v)| (k, serde_json::Value::String(v))),
        );
        let found: Vec<String> = args
            .files
            .iter()
            .flat_map(|file| {
                let content = partial::read(file).unwrap_or_default();
                header_check::warnings(file, &content, &known)
            })
            .collect();
        if !found.is_empty() {
            anyhow::bail!("{}", found.join("\n"));
        }
    }
    // Hurl reads `.env` files strictly: give it copies that read the way the editor and
    // hooks read them, and stop on a bad line naming its file.
    let hurl_config = HurlConfig {
        variables: VariablesConfig {
            files: dotenv::hurl_copies(&config.variables.files, &report_dir)?,
            ..config.variables.clone()
        },
        ..config.clone()
    };
    // Build args with --report-json
    let mut hurl_args = build_hurl_args(&hurl_config, &args.files);
    // Files whose requests all get auth run in one go with it; the others (own
    // credentials, `# @auth none`, a query parameter) run request by request.
    let auth_args = config
        .auth_applied
        .as_ref()
        .map(|a| a.args())
        .unwrap_or_default();
    let files_at = hurl_args.len() - args.files.len();
    hurl_args.splice(files_at..files_at, auth_args);
    hurl_args.push("--report-json".to_string());
    hurl_args.push(report_dir.display().to_string());
    if args.json {
        // Structured results replace the last response body on stdout.
        hurl_args.push("--no-output".to_string());
    }
    // A server can echo a secret back: when there are secrets, the body Hurl prints goes
    // to a file first and is printed with secret values masked.
    let masked_output = masked_output_path(&args, &config, &report_dir);
    if let Some(ref path) = masked_output {
        hurl_args.extend(["--output".to_string(), path.display().to_string()]);
    }

    if std::env::var("HURL_RUNNER_DEBUG").is_ok() {
        eprintln!("hurl args: {:?}", hurl_args);
    }

    // Files with JavaScript hooks run request by request; the rest run in one Hurl call.
    let scripted = scripted_files(&args.files, &config.scripts, config.auth_applied.as_ref());
    if std::env::var_os(NO_SCRIPTS_ENV).is_some()
        && scripted.iter().any(|(_, e)| hooks::has_hooks(e))
    {
        anyhow::bail!(
            "this project turns scripts off for agent runs (\"mcp\": {{\"scripts\": false}} in .hurl/settings.json), and these requests have hooks"
        );
    }
    if gate_proxy().is_some() && config.http.unix_socket.is_some() {
        anyhow::bail!(
            "runs from an agent can't use http.unixSocket: they must go through the host check"
        );
    }
    let fixed = fixed_names(&config, &hurl_args);
    // Files that use what another one captures run in turn, not in one Hurl call.
    let in_turn = !scripted.is_empty() || passing::needs_order(&args.files, &fixed);
    let exit_code = if !in_turn {
        // Execute hurl - output goes to stdout, report goes to temp dir
        // Run the embedded Hurl CLI in-process: no separate `hurl` install is needed.
        let text_from = args.files.first().and_then(|f| partial::text_of(f));
        if text_from.is_some() {
            // Hurl's parallel workers read the file themselves.
            hurl_args.retain(|a| a != "--parallel");
        }
        let hurl_args = std::iter::once(std::ffi::OsString::from("hurl"))
            .chain(hurl_args.iter().map(std::ffi::OsString::from));
        let code = hurl_embedded::exit_code_to_i32(match text_from {
            Some(text) => {
                let path = report_dir.join("partial.hurl");
                fs::write(&path, text).context("writing the requests to run")?;
                hurl_embedded::run_cli_with_text_from(hurl_args, &path)
            }
            None => hurl_embedded::run_cli(hurl_args),
        });
        let captured = hurl_embedded::take_captured();
        hooks::note_captured(&captured);
        runlog::keep_sent(captured.sent);
        print_masked_output(masked_output.as_deref(), &known_secrets(&config));
        code
    } else {
        run_in_turn(
            &args,
            &config,
            &hurl_config,
            &report_dir,
            &scripted,
            fixed,
            masked_output.as_deref(),
        )?
    };

    if let (Some(before), Some(copy)) = (&jar_before, &config.cookies.run_jar) {
        // A redacted cookie isn't saved: it is a secret, and useless as `***`.
        let after = cookie_jar::without_redacted(cookie_jar::read(copy));
        if let Err(e) = cookie_jar::merge_into(&project_jar, before, &after) {
            logging::warn_user(&format!(
                "could not update the cookie jar {}: {e}",
                project_jar.display()
            ));
        }
    }

    // A server can echo a secret back (in a body or header). Hurl only redacts what it
    // prints itself, so mask secret values in the report before the cache and `--json`.
    redact_report(&report_dir, &known_secrets(&config));
    let kept = config.cookies.uses_project_jar();
    curl_with_project_jar(&report_dir, kept.then_some(project_jar.as_path()));
    flag_failed_captures(&report_dir);
    // Files run by Hurl in one go: their steps, from its report.
    let scripted_paths: Vec<&PathBuf> = scripted.iter().map(|(f, _)| f).collect();
    trace_report_steps(&report_dir, &scripted_paths);
    let sources = variable_sources(&config, args.profile.as_deref());
    let logs = run_logs(&report_dir, in_turn, &config, &hurl_config, &sources);
    if jar_before.is_some() {
        let saved = runlog::save_origins(&project_jar);
        if let Err(e) = saved {
            tracing::warn!(error = %e, "could not save where the cookies came from");
        }
    }

    // Parse and cache results
    let workspace_root = std::env::current_dir().unwrap_or_default();
    let cache_dir = workspace_root.join(".hurl/cache");
    let _ = create_private_dir(&cache_dir);

    // Process each hurl file's report
    let mut all_captures = Vec::new();
    let mut unsaved = BTreeSet::new();
    let mut undefined = BTreeSet::new();
    let mut recorded = false;
    let hidden = hooks::NOTED
        .lock()
        .map(|n| n.hidden.clone())
        .unwrap_or_default();
    let results = hooks::read_report(&report_dir.join("report.json"));
    let events = trace::events();
    for hurl_file in &args.files {
        if let Some(result) = result_of(&results, hurl_file) {
            let mut file_results = parse_file_result(result, hurl_file, &report_dir, &sources)?;
            file_results.profile = args.profile.clone();
            for e in &mut file_results.entries {
                e.profile = args.profile.clone();
            }
            // Save assertion and response cache for this file
            let cache_path = cache_path_for(&workspace_root, hurl_file);
            let kept = !is_scratch(hurl_file);
            if let Some(parent) = cache_path.parent().filter(|_| kept) {
                let _ = fs::create_dir_all(parent);
            }

            // History keeps this run as it ran (before merging older results in).
            if let Some(run) = kept
                .then(|| serde_json::to_value(&file_results).ok())
                .flatten()
            {
                let stamp = Utc::now().format("%Y%m%dT%H%M%S%3fZ").to_string();
                match history::write(
                    &workspace_root,
                    &cache_path,
                    &run,
                    &config.history,
                    &stamp,
                    &trace::events_of(&events, hurl_file, &args.files),
                    logs.get(&hurl_file.display().to_string()),
                ) {
                    Ok(Some(path)) => {
                        recorded = true;
                        tracing::info!(run = %path.display(), "run recorded in history")
                    }
                    Ok(None) => {}
                    Err(e) => {
                        tracing::error!(error = %e, file = %hurl_file.display(), "could not record run history");
                        eprintln!("hurl-runner: could not record run history: {e}");
                    }
                }
            }

            // A partial run (one request, or up to a line) keeps the latest results of
            // the requests that didn't run; readers drop any whose content hash is stale.
            if let Some(previous) = fs::read_to_string(&cache_path)
                .ok()
                .and_then(|text| serde_json::from_str::<HurlFileCache>(&text).ok())
            {
                merge_previous_entries(
                    &mut file_results,
                    previous,
                    config.run.from_entry,
                    config.run.to_entry,
                );
            }

            let cache_content = serde_json::to_string_pretty(&file_results)?;
            if kept {
                fs::write(&cache_path, cache_content)?;
            }

            if args.verbose || std::env::var("HURL_RUNNER_DEBUG").is_ok() {
                let passed = file_results
                    .entries
                    .iter()
                    .flat_map(|e| &e.asserts)
                    .filter(|a| a.success)
                    .count();
                let failed = file_results
                    .entries
                    .iter()
                    .flat_map(|e| &e.asserts)
                    .filter(|a| !a.success)
                    .count();
                eprintln!(
                    "Cached results for {}: {} passed, {} failed",
                    hurl_file.display(),
                    passed,
                    failed
                );
            }

            if exit_code == RUNTIME_ERROR {
                undefined.extend(
                    file_results
                        .entries
                        .iter()
                        .flat_map(|e| &e.variables)
                        .filter(|v| v.source == "undefined")
                        .map(|v| v.name.clone()),
                );
            }

            // Collect captures, and for the editors also what hooks set (`vars.set`), so a
            // request sent on its own later sees both.
            // Those of a draft (an agent's is under `.hurl/`) would replace the project's own.
            let draft = !kept || hurl_file.components().any(|c| c.as_os_str() == ".hurl");
            let keeps = !draft || args.cache_captures;
            for entry in file_results.entries.iter().filter(|_| keeps) {
                for capture in &entry.captures {
                    // Redacted, it would reach a later request as `***`.
                    if hidden.contains(&capture.name) && capture.value.contains("***") {
                        unsaved.insert(capture.name.clone());
                    } else {
                        all_captures.push(capture.clone());
                    }
                }
                // A script that makes a value when there is none (`if (!vars.has("id"))`) counts
                // on a fresh start, and has `vars.persist()` for what is to stay.
                for hook in entry.hooks.iter().filter(|_| args.cache_captures) {
                    let Some(vars) = hook["vars"].as_object() else {
                        continue;
                    };
                    for (name, value) in vars {
                        // Secrets come redacted and stay out of the cache.
                        if hidden.contains(name) && value.to_string().contains("***") {
                            unsaved.insert(name.clone());
                            continue;
                        }
                        if value.as_str() == Some("***") || value.is_null() {
                            continue;
                        }
                        all_captures.push(CaptureResult {
                            name: name.clone(),
                            value: match value {
                                Value::String(s) => s.clone(),
                                other => other.to_string(),
                            },
                            literal: !value.is_string(),
                        });
                    }
                }
            }
        }
    }

    if args.cache_file.is_none() {
        note_captures_elsewhere(&config, args.profile.as_deref(), &mut undefined);
        note_capturing_files(&args.files, &undefined);
    }
    if recorded {
        if let Err(e) = history::prune(&workspace_root, &config.history) {
            tracing::error!(error = %e, "could not prune the run history");
            eprintln!("hurl-runner: could not prune the run history: {e}");
        }
    }

    // `vars.persist()` put these in an env file: a cached copy would win over it, also after
    // someone edits the file.
    if let Ok(noted) = hooks::NOTED.lock() {
        all_captures.retain(|c| !noted.persisted.contains(&c.name));
        unsaved.extend(noted.persisted.iter().cloned());
    }
    // Later runs read these as {{name}}.
    if !(all_captures.is_empty() && unsaved.is_empty()) {
        update_env_cache(env_cache_file, &all_captures, &unsaved)?;

        if args.verbose || std::env::var("HURL_RUNNER_DEBUG").is_ok() {
            eprintln!(
                "Cached {} captures to {}",
                all_captures.len(),
                env_cache_file.display()
            );
        }
    }

    let code = exit_code;
    trace::event(
        "run.end",
        "",
        None,
        None,
        serde_json::json!({"exitCode": code, "ms": started.elapsed().as_millis() as u64}),
    );
    if let Some(ref path) = args.trace {
        let run =
            serde_json::json!({"files": args.files, "profile": args.profile, "exitCode": code});
        match trace::write(path, run) {
            Ok(()) => tracing::info!(trace = %path.display(), "trace written"),
            Err(e) => {
                tracing::error!(trace = %path.display(), error = %e, "could not write the trace");
                eprintln!(
                    "hurl-runner: could not write the trace to {}: {e:#}",
                    path.display()
                );
            }
        }
    }
    if args.json {
        let doc = json_results(&report_dir, code, &logs)?;
        println!("{}", serde_json::to_string(&doc)?);
    }
    if summarize {
        let results = fs::read_to_string(report_dir.join("report.json"))
            .ok()
            .and_then(|t| serde_json::from_str::<Vec<Value>>(&t).ok())
            .unwrap_or_default();
        let project = std::env::var(SUITE_ENV).ok().filter(|p| !p.is_empty());
        eprint!(
            "{}",
            suite_summary(
                &args.files,
                &results,
                started.elapsed().as_millis() as u64,
                project.as_deref()
            )
        );
    }
    if let (Some(out), "json") = (&args.output, args.format.as_str()) {
        let doc = json_results(&report_dir, code, &logs)?;
        fs::write(out, serde_json::to_string_pretty(&doc)? + "\n")
            .with_context(|| format!("writing the results to {}", out.display()))?;
    }

    // `exit` skips destructors: remove the report folder first.
    drop(report);

    std::process::exit(code);
}

/// A line per file (passed or failed, requests, time, the failing request's line) and the
/// totals, from Hurl's JSON report. A file missing from the report didn't run (a parse
/// error, or an earlier file stopped the run).
fn suite_summary(files: &[PathBuf], report: &[Value], ms: u64, project: Option<&str>) -> String {
    use std::fmt::Write;
    let mut out = String::new();
    let (mut passed, mut failed, mut not_run, mut requests) = (0, 0, 0, 0);
    let cwd = std::env::current_dir().unwrap_or_default();
    for file in files {
        let shown = file.display().to_string();
        let found = report.iter().find(|r| {
            r["filename"]
                .as_str()
                .is_some_and(|n| n == shown || n.ends_with(&shown) || shown.ends_with(n))
        });
        // A file of another project is named from that project's folder.
        let shown = file
            .strip_prefix(&cwd)
            .map_or(shown.clone(), |p| p.display().to_string());
        let Some(result) = found else {
            not_run += 1;
            let _ = writeln!(out, "  - {shown}: did not run");
            continue;
        };
        let entries = result["entries"].as_array().map_or(&[][..], Vec::as_slice);
        requests += entries.len();
        let time = result["time"].as_u64().unwrap_or(0);
        let plural = if entries.len() == 1 { "" } else { "s" };
        if result["success"].as_bool().unwrap_or(false) {
            passed += 1;
            let _ = writeln!(
                out,
                "  \u{2713} {shown}: passed ({} request{plural}, {time} ms)",
                entries.len()
            );
        } else {
            failed += 1;
            let at = entries
                .iter()
                .find(|e| {
                    e["asserts"]
                        .as_array()
                        .is_some_and(|a| a.iter().any(|a| a["success"] == Value::Bool(false)))
                })
                .or(entries.last())
                .and_then(|e| e["line"].as_u64())
                .map(|l| format!(", line {l}"))
                .unwrap_or_default();
            let _ = writeln!(
                out,
                "  \u{2717} {shown}: failed ({} request{plural}, {time} ms{at})",
                entries.len()
            );
        }
    }
    let total = files.len();
    if let Some(p) = project {
        let _ = write!(out, "{p}: ");
    }
    let _ = write!(
        out,
        "{} file{}, {requests} request{}: {passed} passed, {failed} failed",
        total,
        if total == 1 { "" } else { "s" },
        if requests == 1 { "" } else { "s" },
    );
    if not_run > 0 {
        let _ = write!(out, ", {not_run} did not run");
    }
    let _ = writeln!(out, " ({ms} ms)");
    out
}

/// Trace events for the requests of files Hurl ran in one go (files with hooks trace
/// their requests as they run): when each started and ended, its status and failures.
fn trace_report_steps(report_dir: &Path, skip: &[&PathBuf]) {
    let report = report_dir.join("report.json");
    let Some(files) = fs::read_to_string(&report)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
    else {
        return;
    };
    for f in files.as_array().into_iter().flatten() {
        let Some(name) = f["filename"].as_str() else {
            continue;
        };
        let file = Path::new(name);
        if skip.iter().any(|s| s.as_path() == file) {
            continue;
        }
        for e in f["entries"].as_array().into_iter().flatten() {
            let index = e["index"].as_u64().unwrap_or(0) as u32;
            let line = e["line"].as_u64().unwrap_or(0) as u32;
            let path = trace::step_path(file, None, index);
            let calls = e["calls"].as_array().cloned().unwrap_or_default();
            let last = calls.last();
            let failed: Vec<&Value> = e["asserts"]
                .as_array()
                .into_iter()
                .flatten()
                .filter(|a| a["success"] == Value::Bool(false))
                .collect();
            trace::event(
                "step.end",
                &path,
                Some((file, line)),
                None,
                serde_json::json!({
                    "status": last.map(|c| c["response"]["status"].clone()),
                    "url": last.map(|c| c["request"]["url"].clone()),
                    "startedAt": calls.first().map(|c| c["timings"]["begin_call"].clone()),
                    "ms": e["time"],
                    "failed": failed.iter().map(|a| serde_json::json!({"line": a["line"], "message": a["message"]})).collect::<Vec<_>>(),
                    "ran": !calls.is_empty(),
                }),
            );
        }
    }
}

/// The run log of each file in the report, by the name the report has for it.
fn run_logs(
    report_dir: &Path,
    in_turn: bool,
    config: &HurlConfig,
    hurl_config: &HurlConfig,
    sources: &BTreeMap<String, String>,
) -> BTreeMap<String, Value> {
    let secrets = known_secrets(config);
    let mut vars = hooks::env_variables();
    vars.extend(hooks::read_dotenv_files(&config.variables.files));
    vars.extend(config.variables.inline.clone());
    let args = build_hurl_args(hurl_config, &[]);
    let files = fs::read_to_string(report_dir.join("report.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<Vec<Value>>(&t).ok())
        .unwrap_or_default();
    let mut logs = BTreeMap::new();
    for f in &files {
        let Some(name) = f["filename"].as_str() else {
            continue;
        };
        // Files that ran in turn were logged when they ran.
        if !in_turn {
            let auth = config.auth_applied.as_ref();
            runlog::add_plain(f, name, vars.clone(), sources, auth, &args, &secrets);
        }
        if let Some(log) = runlog::take(name, &secrets) {
            // `--repeat` runs a file more than once: the first is the one that is kept.
            logs.entry(name.to_string()).or_insert(log);
        }
    }
    logs
}

/// Files among `files` whose requests have hooks, with their parsed hook bindings.
fn scripted_files(
    files: &[PathBuf],
    scripts: &hooks::ScriptsConfig,
    auth: Option<&auth::Applied>,
) -> Vec<(PathBuf, Vec<hooks::EntryHooks>)> {
    files
        .iter()
        .filter_map(|f| {
            let content = partial::read(f).ok()?;
            let entries = hooks::entry_hooks(&content, scripts)?;
            let per_request = auth.is_some_and(|a| a.per_request(&content));
            (hooks::has_hooks(&entries) || per_request).then(|| (f.clone(), entries))
        })
        .collect()
}

/// [`secret_values`], and what the run captured as secrets.
fn known_secrets(config: &HurlConfig) -> BTreeMap<String, String> {
    let mut secrets = secret_values(config);
    if let Ok(noted) = hooks::NOTED.lock() {
        let captured = noted.secrets.iter().enumerate();
        secrets.extend(
            captured.map(|(i, v)| (format!("{}{i}", hurl_script::FORMER_SECRET), v.clone())),
        );
    }
    secrets
}

/// Secret values by name: settings and `--secret`, then `HURL_SECRET_<name>`.
fn secret_values(config: &HurlConfig) -> BTreeMap<String, String> {
    let mut secrets: BTreeMap<String, String> = config
        .variables
        .secrets
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    for (k, v) in std::env::vars() {
        if let Some(name) = k.strip_prefix("HURL_SECRET_") {
            secrets.insert(name.to_string(), v);
        }
    }
    secrets
}

/// The cURL commands in the report read the run's private copy of the cookie jar, which is
/// gone once the run ends: point them at the project's jar (run from the project folder),
/// or drop the option when the project keeps no jar.
fn curl_with_project_jar(report_dir: &Path, project_jar: Option<&Path>) {
    let report = report_dir.join("report.json");
    let Some(mut doc) = fs::read_to_string(&report)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
    else {
        return;
    };
    let copy = report_dir.join("cookies.txt").display().to_string();
    // Absolute, so the copied command works from any folder.
    let jar = project_jar.map(|jar| {
        fs::canonicalize(jar)
            .unwrap_or_else(|_| jar.to_path_buf())
            .display()
            .to_string()
    });
    fn fix(v: &mut Value, copy: &str, jar: Option<&str>) {
        match v {
            Value::Object(map) => {
                for (k, v) in map.iter_mut() {
                    match v {
                        Value::String(s) if k == "curl_cmd" && s.contains(copy) => {
                            *s = curl_cookie_option(s, copy, jar);
                        }
                        _ => fix(v, copy, jar),
                    }
                }
            }
            Value::Array(items) => items.iter_mut().for_each(|v| fix(v, copy, jar)),
            _ => {}
        }
    }
    fix(&mut doc, &copy, jar.as_deref());
    let _ = fs::write(&report, doc.to_string());
}

/// Hurl's report has no record of a capture that failed (say, a header the response
/// didn't have): the request shows its asserts as passed and the file just stops. So each
/// capture a request declares but didn't get, in a file that failed, becomes a failed
/// check on its line, and editors and `--json` show the request as failed and why.
fn flag_failed_captures(report_dir: &Path) {
    let report = report_dir.join("report.json");
    let Some(mut doc) = fs::read_to_string(&report)
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
    else {
        return;
    };
    let mut changed = false;
    for file in doc.as_array_mut().into_iter().flatten() {
        if file["success"] != Value::Bool(false) {
            continue;
        }
        let Some(text) = file["filename"]
            .as_str()
            .and_then(|f| fs::read_to_string(f).ok())
        else {
            continue;
        };
        let lines: Vec<&str> = text.lines().collect();
        for entry in file["entries"].as_array_mut().into_iter().flatten() {
            let Some(start) = entry["line"].as_u64().map(|l| l as usize) else {
                continue;
            };
            let got: Vec<String> = entry["captures"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|c| c["name"].as_str().map(str::to_string))
                .collect();
            let missing: Vec<(usize, String, String)> = declared_captures(&lines, start)
                .into_iter()
                .filter(|(_, name, _)| !got.contains(name))
                .collect();
            if missing.is_empty() {
                continue;
            }
            let asserts = entry.as_object_mut().map(|e| {
                e.entry("asserts")
                    .or_insert_with(|| Value::Array(Vec::new()))
            });
            let Some(Value::Array(asserts)) = asserts else {
                continue;
            };
            for (line, name, query) in missing {
                asserts.push(serde_json::json!({
                    "line": line,
                    "success": false,
                    "message": format!("Capture {name} failed: {query} found no value, so the requests after it didn't run"),
                }));
            }
            changed = true;
            // Hurl stops at the first failed capture: the requests after it didn't run.
            break;
        }
    }
    if changed {
        let _ = fs::write(&report, doc.to_string());
    }
}

/// The captures (line, name, query) in the `[Captures]` section of the request that
/// starts on line `start` (1-based), up to the next request.
fn declared_captures(lines: &[&str], start: usize) -> Vec<(usize, String, String)> {
    static CAPTURE: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"^\s*([A-Za-z_][A-Za-z0-9_-]*)\s*:\s*(.+?)\s*$").unwrap());
    static REQUEST: Lazy<Regex> = Lazy::new(|| Regex::new(r"^[A-Z]+\s+\S").unwrap());
    let mut out = Vec::new();
    let mut in_captures = false;
    for (i, raw) in lines.iter().enumerate().skip(start) {
        let t = raw.trim();
        if t.starts_with("HTTP") {
            in_captures = false;
            continue;
        }
        if REQUEST.is_match(t) {
            break;
        }
        if t.starts_with('[') && t.ends_with(']') {
            in_captures = t == "[Captures]";
            continue;
        }
        if in_captures && !t.starts_with('#') {
            if let Some(c) = CAPTURE.captures(t) {
                out.push((i + 1, c[1].to_string(), c[2].to_string()));
            }
        }
    }
    out
}

/// `curl` with its `--cookie <copy>` option pointed at the project's jar, or removed.
/// When Hurl already put the cookies it sent inline (`--cookie 'name=value'`), the
/// file is dropped too: reading it as well would send each cookie twice.
fn curl_cookie_option(curl: &str, copy: &str, jar: Option<&str>) -> String {
    let quoted = format!("--cookie '{copy}'");
    let with = if curl.contains(&quoted) {
        quoted
    } else {
        format!("--cookie {copy}")
    };
    let without = curl.replace(&format!(" {with}"), "").replace(&with, "");
    match jar {
        Some(jar) if !without.contains("--cookie ") => {
            curl.replace(&with, &format!("--cookie {}", shell_quote(jar)))
        }
        _ => without,
    }
}

/// `s` as one shell word.
fn shell_quote(s: &str) -> String {
    if !s.is_empty()
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/._-+:@%".contains(&b))
    {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

/// Replaces secret values, also as they look in JSON, a URL or a form, with `***` in
/// Hurl's JSON report and the text response bodies it stored, except in captures (`.hurl/.env.cache` must keep values that work).
fn redact_report(report_dir: &Path, secrets: &BTreeMap<String, String>) {
    if secrets.values().all(|v| v.is_empty()) {
        return;
    }
    let masks = runlog::masks(secrets);
    let report = report_dir.join("report.json");
    if let Ok(text) = fs::read_to_string(&report) {
        if let Ok(mut doc) = serde_json::from_str::<Value>(&text) {
            redact_except_captures(&mut doc, &masks);
            let _ = fs::write(&report, doc.to_string());
        }
    }
    for entry in walkdir_files(report_dir) {
        if entry == report {
            continue;
        }
        if let Ok(text) = fs::read_to_string(&entry) {
            if let Some(redacted) = runlog::mask_text(&text, &masks) {
                let _ = fs::write(&entry, redacted);
            }
        }
    }
}

fn redact_except_captures(value: &mut Value, masks: &[String]) {
    match value {
        Value::Object(map) => {
            for (k, v) in map.iter_mut() {
                if k != "captures" {
                    redact_except_captures(v, masks);
                }
            }
        }
        Value::Array(items) => items
            .iter_mut()
            .for_each(|v| redact_except_captures(v, masks)),
        Value::String(s) => {
            if let Some(masked) = runlog::mask_text(s, masks) {
                *s = masked;
            }
        }
        _ => {}
    }
}

/// Every file under `dir`, recursively.
fn walkdir_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        for e in fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else {
                out.push(p);
            }
        }
    }
    out
}

/// Names whose value a file of the run can't replace for the files after it: what
/// settings.json, the profile, `--variable` and secrets define, as with cached captures.
fn fixed_names(config: &HurlConfig, hurl_args: &[String]) -> BTreeSet<String> {
    let mut names: BTreeSet<String> = config.variables.inline.keys().cloned().collect();
    names.extend(secret_values(config).into_keys());
    for pair in hurl_args.windows(2).filter(|a| a[0] == "--secrets-file") {
        names.extend(hooks::read_dotenv_files(&[PathBuf::from(&pair[1])]).into_keys());
    }
    names
}

/// Hands what a file without hooks captured to the files after it.
fn pass_on(
    passed: &passing::Passed,
    file: &Path,
    captures: &[(String, Value)],
    redacted: &[String],
    secrets: &[String],
) {
    let vars: BTreeMap<String, Value> = captures.iter().cloned().collect();
    // An empty secret is none: Hurl would replace it between all characters.
    let mut known: BTreeMap<String, String> = vars
        .iter()
        .filter(|(name, _)| redacted.contains(name))
        .filter_map(|(name, v)| Some((name.clone(), v.as_str()?.to_string())))
        .filter(|(_, v)| !v.is_empty())
        .collect();
    let others = secrets.iter().enumerate();
    known.extend(others.map(|(i, v)| (format!("{}{i}", hurl_script::FORMER_SECRET), v.clone())));
    passed.take_in(&file.display().to_string(), &vars, &known);
}

/// Runs every file, scripted ones request by request, plain ones through Hurl directly.
/// Returns the first non-zero exit code.
fn run_in_turn(
    args: &RunArgs,
    config: &HurlConfig,
    hurl_config: &HurlConfig,
    report_dir: &Path,
    scripted: &[(PathBuf, Vec<hooks::EntryHooks>)],
    fixed: BTreeSet<String>,
    masked_output: Option<&Path>,
) -> Result<i32> {
    let root = std::env::current_dir().unwrap_or_default();
    let mut host = hurl_script::ScriptHost::new(root.join(".hurl/scripts"))
        .with_inherited_dirs(levels::inherited_script_dirs(&root));
    if let Some(ms) = config.scripts.timeout_ms {
        host = host.with_timeout(std::time::Duration::from_millis(ms));
    }

    // Lowest precedence first: environment, files, then settings.
    let mut vars = hooks::env_variables();
    vars.extend(hooks::read_dotenv_files(&config.variables.files));
    vars.extend(
        config
            .variables
            .inline
            .iter()
            .map(|(k, v)| (k.clone(), v.clone())),
    );
    let own_secrets = secret_values(config);
    let mut sources = variable_sources(config, args.profile.as_deref());
    sources.extend(
        own_secrets
            .keys()
            .map(|k| (k.clone(), "secret".to_string())),
    );

    let mut code = 0;
    let report_path = report_dir.join("report.json");
    // The finished files' results. Each file starts with no report: Hurl drops from one it
    // adds to what it does not know (hook records, skipped requests), and rereading a
    // growing report for each file would slow long runs down.
    let mut done = Vec::new();
    let passed = passing::Passed::new(report_dir, fixed);
    for file in &args.files {
        let mut file_args = build_hurl_args(hurl_config, &[]);
        let (mut vars, mut sources, mut secrets) =
            (vars.clone(), sources.clone(), own_secrets.clone());
        passed.give(&mut vars, &mut sources, &mut secrets, &mut file_args);
        if let Some(path) = masked_output {
            file_args.extend(["--output".to_string(), path.display().to_string()]);
        }
        let file_code = if let Some((_, entries)) = scripted.iter().find(|(f, _)| f == file) {
            let run = hooks::ScriptedRun {
                // JUnit and TAP for this file are written below, from its merged results.
                base_args: reports::without_own_reports(hooks::without_entry_range(file_args)),
                report_dir: report_dir.to_path_buf(),
                host: host.clone(),
                vars,
                sources,
                secrets,
                profile: args.profile.clone(),
                from_entry: config.run.from_entry,
                to_entry: config.run.to_entry,
                quiet: args.json,
                isolated: false,
                scripts: config.scripts.clone(),
                call_path: String::new(),
                depth: 0,
                auth: config.auth_applied.clone(),
                passed: passed.clone(),
            };
            hooks::run_file(run, file, entries)?
        } else {
            if let Some(a) = &config.auth_applied {
                file_args.extend(a.args());
            }
            file_args.extend(["--report-json".into(), report_dir.display().to_string()]);
            if args.json {
                file_args.push("--no-output".into());
            }
            // The settings' own secrets are among the arguments already.
            for (name, value) in secrets
                .iter()
                .filter(|(name, _)| !own_secrets.contains_key(*name))
            {
                file_args.extend(["--secret".into(), format!("{name}={value}")]);
            }
            file_args.push(file.display().to_string());
            let code = hurl_embedded::run_cli(
                std::iter::once(std::ffi::OsString::from("hurl"))
                    .chain(file_args.iter().map(std::ffi::OsString::from)),
            );
            let captured = hurl_embedded::take_captured();
            hooks::note_captured(&captured);
            runlog::keep_sent(captured.sent);
            pass_on(
                &passed,
                file,
                &captured.captures,
                &captured.redacted,
                &captured.secrets,
            );
            // Logged now: what sets a cookie or sends a request next comes after it.
            let report = hooks::read_report(&report_path);
            if let Some(result) = report.last() {
                let name = file.display().to_string();
                let auth = config.auth_applied.as_ref();
                let own = reports::without_own_reports(build_hurl_args(hurl_config, &[]));
                runlog::add_plain(result, &name, vars, &sources, auth, &own, &secrets);
                // Only scripts read them.
                if !scripted.is_empty() {
                    let steps = hooks::plain_steps(file, result, &captured.captures, report_dir);
                    passed.keep_steps(file, steps.iter());
                }
            }
            hurl_embedded::exit_code_to_i32(code)
        };
        done.extend(hooks::read_report(&report_path));
        let _ = fs::remove_file(&report_path);
        print_masked_output(masked_output, &known_secrets(config));
        if code == 0 {
            code = file_code;
        }
    }
    if !done.is_empty() {
        hooks::write_report(&report_path, &done)?;
    }
    if config.reports.junit.is_some() || config.reports.tap.is_some() {
        let names: Vec<String> = scripted
            .iter()
            .map(|(f, _)| f.display().to_string())
            .collect();
        let results: Vec<Value> = done
            .into_iter()
            .filter(|f| {
                f["filename"]
                    .as_str()
                    .is_some_and(|n| names.iter().any(|m| m == n))
            })
            .collect();
        if !results.is_empty() {
            if let Some(path) = &config.reports.junit {
                reports::add_to_junit(path, &results)?;
            }
            if let Some(path) = &config.reports.tap {
                reports::add_to_tap(path, &results)?;
            }
        }
    }
    Ok(code)
}

/// Where Hurl writes the response it would print, when secrets must be masked in it:
/// only when there are secrets (or captures marked `redact`) and the body would go to stdout.
fn masked_output_path(args: &RunArgs, config: &HurlConfig, report_dir: &Path) -> Option<PathBuf> {
    let printing = !args.json && !config.output.no_output && config.output.output_file.is_none();
    let redacts =
        |f: &PathBuf| partial::read(f).is_ok_and(|text| hooks::has_redacted_captures(&text));
    let secrets = || !secret_values(config).is_empty() || args.files.iter().any(redacts);
    (printing && secrets()).then(|| report_dir.join("stdout.out"))
}

/// Prints what Hurl wrote to `path` with secret values masked, then removes the file.
fn print_masked_output(path: Option<&Path>, secrets: &BTreeMap<String, String>) {
    use std::io::Write;
    let Some(path) = path else { return };
    let Ok(bytes) = fs::read(path) else { return };
    let _ = fs::remove_file(path);
    let mut out = std::io::stdout().lock();
    let _ = match String::from_utf8(bytes) {
        Ok(text) => out.write_all(hooks::redact_secrets(&text, secrets).as_bytes()),
        Err(e) => out.write_all(e.as_bytes()),
    };
    let _ = out.flush();
}

// ============================================================================
// Cache Data Structures
// ============================================================================

/// Cached results for a single hurl file.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct HurlFileCache {
    /// Cache format version (see `CACHE_VERSION`)
    #[serde(default)]
    version: u32,
    /// Hurl version that produced the results
    #[serde(default)]
    hurl_version: String,
    /// Profile the run used, if any
    #[serde(default, skip_serializing_if = "Option::is_none")]
    profile: Option<String>,
    /// Original file path
    file: String,
    /// When the cache was created
    timestamp: String,
    /// Whether all entries succeeded
    success: bool,
    /// Total execution time in ms
    time_ms: u64,
    /// Results for each entry
    entries: Vec<EntryCacheResult>,
}

/// Cached results for a single entry (HTTP request).
#[derive(Debug, Clone, Serialize, Deserialize)]
struct EntryCacheResult {
    /// Entry index (1-based)
    index: u32,
    /// Profile of the run that sent this request: a partial run keeps the results of
    /// earlier ones, which may have used another
    #[serde(default, skip_serializing_if = "Option::is_none")]
    profile: Option<String>,
    /// Line number where entry starts
    line: u32,
    /// Line number where entry ends (exclusive)
    #[serde(default)]
    end_line: u32,
    /// Hash of entry content for cache invalidation
    #[serde(default)]
    content_hash: String,
    /// HTTP method and URL
    request: String,
    /// Whether entry succeeded
    success: bool,
    /// Response status code
    status: Option<u16>,
    /// Execution time in ms
    time_ms: u64,
    /// Assertion results
    asserts: Vec<AssertResult>,
    /// Captured variables
    captures: Vec<CaptureResult>,
    /// Last response of the entry (secrets already redacted by Hurl)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    response: Option<CachedResponse>,
    /// When the entry's first call started and its last call ended (UTC, from Hurl).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    finished_at: Option<String>,
    /// The request as sent on the last call: resolved URL, headers, query and cookies
    /// (secrets redacted by Hurl). Hurl's report has no request body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    sent: Option<CachedRequest>,
    /// Variables the entry's text uses and the layer each value came from (no values).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    variables: Vec<VariableUse>,
    /// What each JavaScript hook of the entry did: variables set, tests, logs, errors.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    hooks: Vec<Value>,
    /// The request's `# @name`, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    name: Option<String>,
    /// Why a hook or an `onError` handler skipped the request; it then counts as passed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    skipped: Option<String>,
    /// The request as a cURL command line (secrets redacted), for "Copy as cURL" later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    curl: Option<String>,
}

/// The resolved request of an entry's last call.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedRequest {
    method: String,
    url: String,
    #[serde(default)]
    headers: Vec<CachedHeader>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    query: Vec<CachedHeader>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    cookies: Vec<CachedHeader>,
}

/// A `{{name}}` an entry uses and where its value came from.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
struct VariableUse {
    name: String,
    /// `secret`, `profile <name>`, `settings.json`, a variables file path, `env
    /// HURL_VARIABLE_<name>`, `capture (request N)`, `hook <script> (request N)`,
    /// `function`, or `undefined`.
    source: String,
}

/// Version of the `.hurl/cache/*.json` format. 2 adds `version`, `hurl_version`,
/// `profile` and per-entry `response`, and mirrors the source path under `cache/`.
/// 3 adds per-entry `started_at`, `finished_at`, `sent`, `variables` and `hooks`, and a
/// run of some requests keeps the latest results of the others.
const CACHE_VERSION: u32 = 3;

/// Bodies above this size are not cached (completion only needs their shape).
const CACHE_BODY_LIMIT: usize = 1024 * 1024;

/// The response of an entry's last call, kept for editor completion and viewers.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedResponse {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    content_type: Option<String>,
    #[serde(default)]
    headers: Vec<CachedHeader>,
    /// JSON bodies as JSON, other UTF-8 bodies as a string; binary or oversized bodies are left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    body: Option<Value>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct CachedHeader {
    name: String,
    value: String,
}

/// Reads the body file Hurl's JSON report points at and keeps it if small and textual.
fn cached_body(report_dir: &Path, rel: &str) -> Option<Value> {
    let bytes = fs::read(report_dir.join(rel)).ok()?;
    if bytes.len() > CACHE_BODY_LIMIT {
        return None;
    }
    let text = String::from_utf8(bytes).ok()?;
    Some(serde_json::from_str::<Value>(&text).unwrap_or(Value::String(text)))
}

/// The request a call of Hurl's JSON report sent.
fn cached_request(call: &Value) -> Option<CachedRequest> {
    let req = call.get("request")?;
    let pairs = |key: &str| -> Vec<CachedHeader> {
        req.get(key)
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|h| {
                        Some(CachedHeader {
                            name: h.get("name")?.as_str()?.to_string(),
                            value: h.get("value")?.as_str()?.to_string(),
                        })
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    Some(CachedRequest {
        method: req.get("method")?.as_str()?.to_string(),
        url: req.get("url")?.as_str()?.to_string(),
        headers: pairs("headers"),
        query: pairs("query_string"),
        cookies: pairs("cookies"),
    })
}

fn record_hook_variables(dynamic: &mut BTreeMap<String, String>, hook: &Value, index: u32) {
    let script = hook["script"].as_str().unwrap_or("script");
    for name in hook["vars"].as_object().into_iter().flat_map(|m| m.keys()) {
        dynamic.insert(name.clone(), format!("hook {script} (request {index})"));
    }
}

/// The `# @name <name>` in the comment block right above the request at 1-based `line`.
fn entry_name(lines: &[&str], line: u32) -> Option<String> {
    let mut l = (line as usize).checked_sub(1)?;
    while l > 0 {
        let above = lines.get(l - 1)?.trim();
        if !above.starts_with('#') {
            break;
        }
        if let Some(n) = above.trim_start_matches('#').trim().strip_prefix("@name ") {
            return Some(n.trim().to_string()).filter(|n| !n.is_empty());
        }
        l -= 1;
    }
    None
}

/// Hurl's built-in functions, usable as `{{newUuid}}`.
const HURL_FUNCTIONS: &[&str] = &["newUuid", "newDate", "getEnv"];

/// The `{{name}}`s in `lines`, in order of first use, with where each value comes from:
/// a variable set earlier in the run, else the configured layers, else `undefined`.
fn variable_uses(
    lines: &[&str],
    dynamic: &BTreeMap<String, String>,
    sources: &BTreeMap<String, String>,
) -> Vec<VariableUse> {
    let mut uses: Vec<VariableUse> = Vec::new();
    for line in lines {
        if line.trim_start().starts_with('#') {
            continue;
        }
        let mut rest = *line;
        while let Some(open) = rest.find("{{") {
            let after = &rest[open + 2..];
            let Some(close) = after.find("}}") else {
                break;
            };
            let expr = after[..close].trim();
            rest = &after[close + 2..];
            // `{{name}}`, or `{{name | filter}}` / `{{getEnv "X"}}`: the first word is the name.
            let name: String = expr
                .chars()
                .take_while(|c| c.is_ascii_alphanumeric() || *c == '_' || *c == '-')
                .collect();
            if name.is_empty() || uses.iter().any(|u| u.name == name) {
                continue;
            }
            let source = if let Some(s) = dynamic.get(&name) {
                s.clone()
            } else if let Some(s) = sources.get(&name) {
                s.clone()
            } else if HURL_FUNCTIONS.contains(&name.as_str()) {
                "function".to_string()
            } else {
                "undefined".to_string()
            };
            uses.push(VariableUse { name, source });
        }
    }
    uses
}

/// Where each configured variable's value comes from, by name, in Hurl's precedence:
/// `HURL_VARIABLE_*` environment variables, then variables files in order, then inline
/// settings (or the active profile), then secrets.
fn variable_sources(config: &HurlConfig, profile: Option<&str>) -> BTreeMap<String, String> {
    let mut sources = BTreeMap::new();
    for (k, _) in std::env::vars() {
        if let Some(name) = k.strip_prefix("HURL_VARIABLE_") {
            sources.insert(name.to_string(), format!("env {k}"));
        }
    }
    let root = std::env::current_dir().unwrap_or_default();
    for file in &config.variables.files {
        let label = levels::shown_from(file, &root);
        for name in hooks::read_dotenv_files(std::slice::from_ref(file)).into_keys() {
            sources.insert(name, label.clone());
        }
    }
    let profile_vars = profile
        .and_then(|p| config.profiles.get(p))
        .map(|p| &p.variables);
    for name in config.variables.inline.keys() {
        if SPECIAL_VAR_KEYS.contains(&name.as_str()) {
            continue;
        }
        let source = match (profile, profile_vars) {
            (Some(p), Some(vars)) if vars.contains_key(name) => format!("profile {p}"),
            _ => config
                .inline_origins
                .get(name)
                .map(|p| levels::shown_from(p, &root))
                .unwrap_or_else(|| "settings.json".to_string()),
        };
        sources.insert(name.clone(), source);
    }
    for name in config.variables.secrets.keys() {
        sources.insert(name.clone(), "secret".to_string());
    }
    for (k, _) in std::env::vars() {
        if let Some(name) = k.strip_prefix("HURL_SECRET_") {
            sources.insert(name.to_string(), "secret".to_string());
        }
    }
    sources
}

/// Builds the cached response from a call of Hurl's JSON report.
fn cached_response(call: &Value, report_dir: &Path) -> Option<CachedResponse> {
    let resp = call.get("response")?;
    let headers: Vec<CachedHeader> = resp
        .get("headers")
        .and_then(Value::as_array)
        .map(|hs| {
            hs.iter()
                .filter_map(|h| {
                    Some(CachedHeader {
                        name: h.get("name")?.as_str()?.to_string(),
                        value: h.get("value")?.as_str()?.to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default();
    let content_type = headers
        .iter()
        .find(|h| h.name.eq_ignore_ascii_case("content-type"))
        .map(|h| h.value.clone());
    let body = resp
        .get("body")
        .and_then(Value::as_str)
        .and_then(|rel| cached_body(report_dir, rel));
    Some(CachedResponse {
        content_type,
        headers,
        body,
    })
}

/// Whether `file` is the copy VS Code runs of a notebook with unsaved changes
/// (`.name.notebook.hurl`), which is gone after the run: its results are printed, not kept.
fn is_scratch(file: &Path) -> bool {
    file.file_name().is_some_and(|n| {
        let name = n.to_string_lossy();
        name.starts_with('.') && name.ends_with(".notebook.hurl")
    })
}

/// Where the cache for `hurl_file` lives: its path relative to the project root,
/// mirrored under `.hurl/cache/`, so files with the same name in different folders differ.
fn cache_path_for(root: &Path, hurl_file: &Path) -> PathBuf {
    // Relative paths are relative to the project root. Canonicalize both sides so a
    // symlinked folder (macOS /var -> /private/var) still strips.
    let abs = |p: &Path| {
        let joined = if p.is_absolute() {
            p.to_path_buf()
        } else {
            root.join(p)
        };
        joined.canonicalize().unwrap_or(joined)
    };
    let file = abs(hurl_file);
    let rel = file
        .strip_prefix(abs(root))
        .map(Path::to_path_buf)
        .unwrap_or_else(|_| PathBuf::from(file.file_name().unwrap_or_default()));
    let mut name = rel.into_os_string();
    name.push(".json");
    root.join(".hurl/cache").join(name)
}

/// Compute a simple hash of a string (FNV-1a style)
fn compute_content_hash(content: &str) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    content.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// Result of a single assertion.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct AssertResult {
    /// Line number of the assertion
    line: u32,
    /// Whether assertion passed
    success: bool,
    /// Error message if failed; for a hook test, also when it passed
    #[serde(skip_serializing_if = "Option::is_none")]
    message: Option<String>,
    /// For a hook `test()`: its name (the line is the hook's `# @before`/`# @after`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    test: Option<String>,
}

/// Result of a capture.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct CaptureResult {
    name: String,
    value: String,
    /// A number, boolean or null (not text): cached unquoted so it keeps its type.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    literal: bool,
}

/// The result of `hurl_file` among a report's. Folders often hold files with the same name,
/// so the whole path decides.
fn result_of<'a>(results: &'a [Value], hurl_file: &Path) -> Option<&'a Value> {
    let name = |r: &'a Value| r["filename"].as_str().map(Path::new);
    results
        .iter()
        .find(|r| name(r) == Some(hurl_file))
        .or_else(|| {
            results.iter().find(|r| {
                name(r).is_some_and(|n| {
                    !n.as_os_str().is_empty() && (n.ends_with(hurl_file) || hurl_file.ends_with(n))
                })
            })
        })
}

/// Parses a single file result from the hurl report.
fn parse_file_result(
    file_result: &Value,
    hurl_file: &Path,
    report_dir: &Path,
    sources: &BTreeMap<String, String>,
) -> Result<HurlFileCache> {
    let success = file_result
        .get("success")
        .and_then(|s| s.as_bool())
        .unwrap_or(false);

    let time_ms = file_result
        .get("time")
        .and_then(|t| t.as_u64())
        .unwrap_or(0);

    // Read hurl file content for computing entry hashes
    let file_content = fs::read_to_string(hurl_file).unwrap_or_default();
    let file_lines: Vec<&str> = file_content.lines().collect();
    let total_lines = file_lines.len() as u32;

    let mut entries = Vec::new();
    // Variables set while the file ran (captures, hooks), by name: where they came from.
    let mut dynamic: BTreeMap<String, String> = BTreeMap::new();

    if let Some(entry_array) = file_result.get("entries").and_then(|e| e.as_array()) {
        // First pass: collect all entry start lines
        let entry_lines: Vec<u32> = entry_array
            .iter()
            .filter_map(|e| {
                e.get("line")
                    .and_then(|l| l.as_u64())
                    .and_then(|l| u32::try_from(l).ok())
            })
            .collect();

        for (entry_idx, entry) in entry_array.iter().enumerate() {
            let index = entry
                .get("index")
                .and_then(|i| i.as_u64())
                .and_then(|i| u32::try_from(i).ok())
                .unwrap_or(0);

            let line = entry
                .get("line")
                .and_then(|l| l.as_u64())
                .and_then(|l| u32::try_from(l).ok())
                .unwrap_or(0);

            let entry_time = entry.get("time").and_then(|t| t.as_u64()).unwrap_or(0);

            // Get request info from calls[0].request
            let mut request = String::new();
            let mut status = None;
            let response = entry
                .get("calls")
                .and_then(Value::as_array)
                .and_then(|calls| calls.last())
                .and_then(|call| cached_response(call, report_dir));
            if let Some(calls) = entry.get("calls").and_then(|c| c.as_array()) {
                if let Some(call) = calls.first() {
                    if let Some(req) = call.get("request") {
                        let method = req.get("method").and_then(|m| m.as_str()).unwrap_or("???");
                        let url = req.get("url").and_then(|u| u.as_str()).unwrap_or("");
                        request = format!("{} {}", method, url);
                    }
                }
                // The status of the response kept (the last one, after redirects), as
                // `HTTP <status>` asserts it.
                if let Some(resp) = calls.last().and_then(|c| c.get("response")) {
                    status = resp
                        .get("status")
                        .and_then(|s| s.as_u64())
                        .map(|s| s as u16);
                }
            }

            // Parse assertions
            let mut asserts = Vec::new();
            if let Some(assert_array) = entry.get("asserts").and_then(|a| a.as_array()) {
                for assert in assert_array {
                    let assert_line =
                        assert.get("line").and_then(|l| l.as_u64()).unwrap_or(0) as u32;

                    let assert_success = assert
                        .get("success")
                        .and_then(|s| s.as_bool())
                        .unwrap_or(false);

                    let test = assert
                        .get("test")
                        .and_then(|t| t.as_str())
                        .map(str::to_string);
                    let message = if !assert_success || test.is_some() {
                        assert
                            .get("message")
                            .and_then(|m| m.as_str())
                            .map(|s| s.to_string())
                    } else {
                        None
                    };

                    asserts.push(AssertResult {
                        line: assert_line,
                        success: assert_success,
                        message,
                        test,
                    });
                }
            }

            // Parse captures
            let mut captures = Vec::new();
            if let Some(capture_array) = entry.get("captures").and_then(|c| c.as_array()) {
                for capture in capture_array {
                    if let (Some(name), Some(value)) = (
                        capture.get("name").and_then(|n| n.as_str()),
                        capture.get("value"),
                    ) {
                        let value_str = match value {
                            Value::String(s) => s.clone(),
                            Value::Number(n) => n.to_string(),
                            Value::Bool(b) => b.to_string(),
                            Value::Null => "".to_string(),
                            _ => value.to_string(),
                        };
                        captures.push(CaptureResult {
                            name: name.to_string(),
                            value: value_str,
                            literal: matches!(value, Value::Number(_) | Value::Bool(_)),
                        });
                    }
                }
            }

            let entry_success = asserts.iter().all(|a| a.success);

            let calls = entry.get("calls").and_then(Value::as_array);
            let started_at = calls
                .and_then(|c| c.first())
                .and_then(|c| c["timings"]["begin_call"].as_str())
                .map(str::to_string);
            let finished_at = calls
                .and_then(|c| c.last())
                .and_then(|c| c["timings"]["end_call"].as_str())
                .map(str::to_string);
            let sent = calls.and_then(|c| c.last()).and_then(cached_request);
            let hooks: Vec<Value> = entry
                .get("hooks")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();

            // Calculate end_line (start of next entry, or end of file)
            let end_line = entry_lines
                .get(entry_idx + 1)
                .copied()
                .unwrap_or(total_lines + 1);

            // Extract entry text and compute hash
            let content_hash = if line > 0 && (line as usize) <= file_lines.len() {
                let start_idx = (line - 1) as usize;
                let end_idx = ((end_line - 1) as usize).min(file_lines.len());
                let entry_text: String = file_lines[start_idx..end_idx].join("\n");
                compute_content_hash(&entry_text)
            } else {
                String::new()
            };

            // Variables: before hooks run first, then the request, then captures and after hooks.
            for hook in hooks.iter().filter(|h| h["phase"] == "before") {
                record_hook_variables(&mut dynamic, hook, index);
            }
            let variables = if line > 0 && (line as usize) <= file_lines.len() {
                let start_idx = (line - 1) as usize;
                let end_idx = ((end_line - 1) as usize).min(file_lines.len());
                variable_uses(&file_lines[start_idx..end_idx], &dynamic, sources)
            } else {
                Vec::new()
            };
            for c in &captures {
                dynamic.insert(c.name.clone(), format!("capture (request {index})"));
            }
            for hook in hooks.iter().filter(|h| h["phase"] == "after") {
                record_hook_variables(&mut dynamic, hook, index);
            }

            let skipped = entry
                .get("skipped")
                .and_then(Value::as_str)
                .map(str::to_string);
            let curl = entry
                .get("curl_cmd")
                .and_then(Value::as_str)
                .filter(|c| !c.is_empty())
                .map(str::to_string);
            entries.push(EntryCacheResult {
                profile: None,
                curl,
                index,
                line,
                end_line,
                content_hash,
                request,
                success: entry_success || skipped.is_some(),
                status,
                time_ms: entry_time,
                asserts,
                captures,
                response,
                started_at,
                finished_at,
                sent,
                variables,
                hooks,
                name: entry_name(&file_lines, line),
                skipped,
            });
        }
    }

    Ok(HurlFileCache {
        version: CACHE_VERSION,
        hurl_version: hurl_embedded::HURL_VERSION.trim().to_string(),
        profile: None,
        file: hurl_file.to_string_lossy().to_string(),
        timestamp: chrono_lite_now(),
        success,
        time_ms,
        entries,
    })
}

/// Adds the entries of an earlier cache that this run didn't execute, in file order.
fn merge_previous_entries(
    current: &mut HurlFileCache,
    previous: HurlFileCache,
    from_entry: Option<u32>,
    to_entry: Option<u32>,
) {
    if previous.version < 2 {
        return;
    }
    let ran: std::collections::HashSet<u32> = current.entries.iter().map(|e| e.index).collect();
    // Requests the run was asked for but didn't reach (it stopped at a failure) keep no
    // old result: an old pass would read as a pass of this run.
    let asked = |i: u32| from_entry.is_none_or(|f| i >= f) && to_entry.is_none_or(|t| i <= t);
    let kept: Vec<EntryCacheResult> = previous
        .entries
        .into_iter()
        .filter(|e| !ran.contains(&e.index) && !asked(e.index))
        .collect();
    if kept.is_empty() {
        return;
    }
    current.entries.extend(kept);
    current.entries.sort_by_key(|e| e.index);
    current.success = current.entries.iter().all(|e| e.success);
}

/// Hurl's exit code when a request could not be sent, as with an undefined variable.
const RUNTIME_ERROR: i32 = 3;

/// Says so when a variable the run lacked was captured by runs with another profile: values
/// don't cross profiles, which looks like a lost login after switching.
fn note_captures_elsewhere(
    config: &HurlConfig,
    profile: Option<&str>,
    undefined: &mut BTreeSet<String>,
) {
    let root = std::env::current_dir().unwrap_or_default();
    let mut others: Vec<Option<&str>> = config.profiles.keys().map(|p| Some(p.as_str())).collect();
    others.sort();
    others.insert(0, None);
    others.retain(|p| *p != profile);
    let captured: Vec<(Option<&str>, String)> = others
        .into_iter()
        .filter_map(|p| Some((p, fs::read_to_string(capture_file(&root, p)).ok()?)))
        .collect();
    let shown = |p: Option<&str>| match p {
        Some(p) => format!("profile {p:?}"),
        None => "no profile".to_string(),
    };
    undefined.retain(|name| {
        let start = format!("{name}=");
        let Some((from, _)) = captured
            .iter()
            .find(|(_, text)| text.lines().any(|l| l.starts_with(&start)))
        else {
            return true;
        };
        eprintln!(
            "note: {name} was captured with {}, and this run uses {}. Each profile keeps its own captures: send the request that captures {name} with this one too.",
            shown(*from),
            shown(profile),
        );
        false
    });
}

/// Says which files capture the variables the run lacked, when they didn't run before the
/// file that needs them.
fn note_capturing_files(files: &[PathBuf], undefined: &BTreeSet<String>) {
    if undefined.is_empty() {
        return;
    }
    let root = std::env::current_dir().unwrap_or_default();
    let shown = |f: &Path| f.strip_prefix(&root).unwrap_or(f).display().to_string();
    let mut notes: BTreeMap<(String, String, bool), Vec<&str>> = BTreeMap::new();
    for name in undefined {
        let uses = |f: &PathBuf| {
            let entries = partial::read(f).map(|text| dataflow::parse_entries(&text));
            entries.is_ok_and(|all| all.iter().any(|e| e.uses.contains(name)))
        };
        let Some(at) = files.iter().position(uses) else {
            continue;
        };
        let Some((by, redacted)) = passing::captured_by(&root, &files[at], name) else {
            continue;
        };
        // It did run, and captured nothing: its own error says why.
        let by = shown(&by);
        if !files[..at].iter().any(|f| shown(f) == by) {
            let user = shown(&files[at]);
            notes.entry((by, user, redacted)).or_default().push(name);
        }
    }
    for ((by, user, redacted), names) in notes {
        let what = format!(
            "{} {} captured in {by}",
            names.join(" and "),
            if names.len() == 1 { "is" } else { "are" }
        );
        if redacted {
            eprintln!("note: {what}, marked redact, so never saved: run {by} before {user} in the same run.");
        } else {
            eprintln!("note: {what}: run {by} before {user}, in the same run or an earlier one.");
        }
    }
}

/// Updates .env.cache file with new captures, merging with existing values.
///
/// Values are written so that Hurl reads back exactly what was captured (see
/// [`dotenv::cache_line`]); a value over several lines can't be, and is left out with a
/// note. Runs at the same time take turns through a lock on the file, so none loses the
/// captures of another. An older value of an `unsaved` capture is dropped: it is a secret
/// now.
fn update_env_cache(
    cache_file: &Path,
    new_captures: &[CaptureResult],
    unsaved: &BTreeSet<String>,
) -> Result<()> {
    use std::io::{Read, Seek, SeekFrom};

    if let Some(parent) = cache_file.parent() {
        let _ = fs::create_dir_all(parent);
    }
    // Captures are often tokens: ignored by Git before the first one is written.
    if let Err(e) = git_ignore::keep_out_of_git(cache_file) {
        logging::warn_user(&format!(
            "could not add {} to .hurl/.gitignore ({e}): don't commit it, it can hold tokens",
            cache_file.display()
        ));
    }
    let mut options = fs::OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    let mut file = options
        .open(cache_file)
        .with_context(|| format!("Failed to open cache file: {}", cache_file.display()))?;
    file.lock()
        .with_context(|| format!("Failed to lock cache file: {}", cache_file.display()))?;
    let mut content = String::new();
    file.read_to_string(&mut content)?;

    // name -> the text after `=`, as written. Lines Hurl can't read (an earlier version
    // wrote values over several lines) are dropped.
    let mut cache: BTreeMap<String, String> = BTreeMap::new();
    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some((name, raw)) = line.split_once('=') {
            // Earlier versions saved redacted captures.
            if raw == "\"***\"" {
                continue;
            }
            if raw.starts_with('"') && (raw.len() < 2 || !raw.ends_with('"')) {
                continue;
            }
            cache.insert(name.trim().to_string(), raw.to_string());
        }
    }

    cache.retain(|name, _| !unsaved.contains(name));
    for c in new_captures {
        match dotenv::cache_line(&c.name, &c.value, c.literal) {
            Some(line) => {
                let raw = line[c.name.len() + 1..].to_string();
                cache.insert(c.name.clone(), raw);
            }
            None => {
                cache.remove(&c.name);
                eprintln!(
                    "note: capture {} is not cached in {}: its value spans several lines",
                    c.name,
                    cache_file.display()
                );
            }
        }
    }

    let mut out = String::new();
    out.push_str(dotenv::CACHE_HEADER);
    out.push('\n');
    out.push_str(
        "# Written by Hurl runs. Don't edit: the next run replaces the values it captures.\n",
    );
    out.push_str(&format!("# Last updated: {}\n\n", chrono_lite_now()));
    for (name, raw) in &cache {
        out.push_str(&format!("{name}={raw}\n"));
    }
    file.seek(SeekFrom::Start(0))?;
    file.set_len(0)?;
    file.write_all(out.as_bytes())
        .with_context(|| format!("Failed to write cache file: {}", cache_file.display()))?;
    Ok(())
}

/// Parses a .env file into a HashMap.
#[cfg(test)]
fn parse_env_file(content: &str) -> HashMap<String, String> {
    let mut vars = HashMap::new();

    for line in content.lines() {
        let trimmed = line.trim();

        // Skip comments and empty lines
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        // Parse KEY=VALUE
        if let Some(eq_pos) = trimmed.find('=') {
            let key = trimmed[..eq_pos].trim().to_string();
            let value = trimmed[eq_pos + 1..].trim();

            // Remove surrounding quotes if present
            let value = if (value.starts_with('"') && value.ends_with('"'))
                || (value.starts_with('\'') && value.ends_with('\''))
            {
                value[1..value.len() - 1].to_string()
            } else {
                value.to_string()
            };

            vars.insert(key, value);
        }
    }

    vars
}

/// Escapes special characters in env values. (No longer used for the cache: Hurl does
/// not unescape. Kept for its regression tests.)
#[cfg(test)]
fn escape_env_value(value: &str) -> String {
    // If value contains spaces, newlines, or special chars, quote it
    if value.contains(' ')
        || value.contains('\n')
        || value.contains('"')
        || value.contains('\'')
        || value.contains('#')
        || value.contains('$')
    {
        // Use double quotes and escape internal double quotes
        format!("\"{}\"", value.replace('\\', "\\\\").replace('"', "\\\""))
    } else {
        value.to_string()
    }
}

/// Returns current timestamp in UTC.
fn chrono_lite_now() -> String {
    Utc::now().format("%Y-%m-%d %H:%M:%S UTC").to_string()
}

#[cfg(test)]
mod tests {
    //! Regression test suite. Do not modify existing tests — only add new ones for new features.

    use super::*;
    use serde_json::json;

    // ========================================================================
    // toml_to_json tests
    // ========================================================================

    #[test]
    fn only_the_copy_of_an_unsaved_notebook_leaves_no_results() {
        assert!(is_scratch(Path::new("api/.users.notebook.hurl")));
        for kept in ["users.hurl", ".users.hurl", "users.notebook.hurl"] {
            assert!(!is_scratch(Path::new(kept)), "{kept}");
        }
    }

    #[test]
    fn toml_simple_table() {
        // A table without special keys (files/secrets) should produce
        // all keys at the top level with no "inline" wrapper.
        let toml_val: toml::Value = toml::from_str(
            r#"
            host = "https://example.com"
            port = 8080
            debug = true
        "#,
        )
        .unwrap();

        let result = toml_to_json(toml_val);
        assert_eq!(result["host"], json!("https://example.com"));
        assert_eq!(result["port"], json!(8080));
        assert_eq!(result["debug"], json!(true));
        // No inline key should be present
        assert!(result.get("inline").is_none());
    }

    #[test]
    fn toml_with_files_key() {
        // When a table contains the special "files" key, the remaining
        // non-special keys should be wrapped under "inline".
        let toml_val: toml::Value = toml::from_str(
            r#"
            files = ["vars.env"]
            host = "https://example.com"
            port = 8080
        "#,
        )
        .unwrap();

        let result = toml_to_json(toml_val);
        // "files" stays at top level
        assert_eq!(result["files"], json!(["vars.env"]));
        // Other keys are nested under "inline"
        assert_eq!(result["inline"]["host"], json!("https://example.com"));
        assert_eq!(result["inline"]["port"], json!(8080));
    }

    #[test]
    fn toml_with_secrets_key() {
        // When a table contains the special "secrets" key, the remaining
        // non-special keys should be wrapped under "inline".
        let toml_val: toml::Value = toml::from_str(
            r#"
            [secrets]
            api_key = "secret123"

            [other_section]
            value = "hello"
        "#,
        )
        .unwrap();

        // This is a top-level table with "secrets" and "other_section" keys
        let result = toml_to_json(toml_val);
        // "secrets" stays at top level
        assert!(result.get("secrets").is_some());
        // "other_section" goes to "inline"
        assert!(result.get("inline").is_some());
        assert!(result["inline"].get("other_section").is_some());
    }

    #[test]
    fn toml_no_special_keys() {
        // A table with no files/secrets/secrets_file keys should pass
        // all keys through directly without wrapping in "inline".
        let toml_val: toml::Value = toml::from_str(
            r#"
            name = "test"
            count = 42
        "#,
        )
        .unwrap();

        let result = toml_to_json(toml_val);
        assert_eq!(result["name"], json!("test"));
        assert_eq!(result["count"], json!(42));
        assert!(result.get("inline").is_none());
        assert!(result.get("files").is_none());
        assert!(result.get("secrets").is_none());
    }

    // ========================================================================
    // find_entry_at_line tests
    // ========================================================================

    #[test]
    fn entry_first_line() {
        let content = "GET https://example.com\nHTTP 200\n";
        assert_eq!(find_entry_at_line(content, 1), Some(1));
        // Line 0 doesn't exist; it must not underflow.
        assert_eq!(find_entry_at_line(content, 0), Some(1));
    }

    #[test]
    fn entry_second_entry() {
        let content =
            "GET https://example.com\nHTTP 200\n\nPOST https://example.com/api\nHTTP 201\n";
        // Line 4 is the POST line — second entry
        assert_eq!(find_entry_at_line(content, 4), Some(2));
        // Line 5 is the HTTP 201 response assertion — still in second entry
        assert_eq!(find_entry_at_line(content, 5), Some(2));
    }

    #[test]
    fn entry_before_first() {
        let content = "# This is a comment\n# Another comment\nGET https://example.com\nHTTP 200\n";
        // Comments above the first request belong to it: never the whole file.
        assert_eq!(find_entry_at_line(content, 1), Some(1));
        assert_eq!(find_entry_at_line(content, 2), Some(1));
        // Blank lines before the first request too.
        assert_eq!(
            find_entry_at_line("\n\nGET https://example.com\n", 1),
            Some(1)
        );
    }

    #[test]
    fn entry_comment_block_above_request() {
        let content = "# @name a\nGET https://a\nHTTP 200\n\n# @name b\n# @before s.js\nGET https://b\nHTTP 200\n";
        assert_eq!(
            find_entry_at_line(content, 4),
            Some(1),
            "blank line after a"
        );
        assert_eq!(find_entry_at_line(content, 5), Some(2), "# @name b");
        assert_eq!(find_entry_at_line(content, 6), Some(2), "# @before");
        assert_eq!(find_entry_at_line(content, 8), Some(2));
    }

    #[test]
    fn entry_ignores_methods_inside_fenced_bodies() {
        let content =
            "POST https://a\n```\nGET is not a request here\n```\nHTTP 200\n\nGET https://b\n";
        assert_eq!(find_entry_at_line(content, 5), Some(1));
        assert_eq!(find_entry_at_line(content, 7), Some(2));
    }

    #[test]
    fn a_method_of_ones_own_is_a_request() {
        // Hurl sends it, so it counts: the next request must not get its number.
        let content = "GET http://a\nHTTP 200\n\nSEARCH http://b\nHTTP 200\n\nGET http://c\n";
        assert_eq!(find_entry_at_line(content, 4), Some(2));
        assert_eq!(find_entry_at_line(content, 7), Some(3));
    }

    #[test]
    fn entry_on_method_line() {
        let content = "# comment\nGET https://example.com\nHTTP 200\n\nPOST https://example.com/data\nHTTP 201\n";
        // Line 2 is the GET method line — entry 1
        assert_eq!(find_entry_at_line(content, 2), Some(1));
        // Line 5 is the POST method line — entry 2
        assert_eq!(find_entry_at_line(content, 5), Some(2));
    }

    #[test]
    fn entry_past_end() {
        let content = "GET https://example.com\nHTTP 200\n";
        // Line 100 is well past the end — returns the last entry
        assert_eq!(find_entry_at_line(content, 100), Some(1));
    }

    #[test]
    fn entry_empty_file() {
        assert_eq!(find_entry_at_line("", 1), None);
    }

    // ========================================================================
    // parse_env_file tests
    // ========================================================================

    #[test]
    fn env_simple() {
        let result = parse_env_file("KEY=value");
        assert_eq!(result.get("KEY").unwrap(), "value");
    }

    #[test]
    fn env_double_quoted() {
        let result = parse_env_file("KEY=\"value\"");
        assert_eq!(result.get("KEY").unwrap(), "value");
    }

    #[test]
    fn env_single_quoted() {
        let result = parse_env_file("KEY='value'");
        assert_eq!(result.get("KEY").unwrap(), "value");
    }

    #[test]
    fn env_with_comments() {
        let content = "# This is a comment\nKEY1=val1\n# Another comment\nKEY2=val2\n";
        let result = parse_env_file(content);
        assert_eq!(result.len(), 2);
        assert_eq!(result.get("KEY1").unwrap(), "val1");
        assert_eq!(result.get("KEY2").unwrap(), "val2");
    }

    #[test]
    fn env_empty_lines() {
        let content = "\n\nKEY1=val1\n\n\nKEY2=val2\n\n";
        let result = parse_env_file(content);
        assert_eq!(result.len(), 2);
        assert_eq!(result.get("KEY1").unwrap(), "val1");
        assert_eq!(result.get("KEY2").unwrap(), "val2");
    }

    // ========================================================================
    // escape_env_value tests
    // ========================================================================

    #[test]
    fn escape_simple() {
        assert_eq!(escape_env_value("hello"), "hello");
    }

    #[test]
    fn escape_with_spaces() {
        let result = escape_env_value("hello world");
        assert!(result.starts_with('"') && result.ends_with('"'));
        assert!(result.contains("hello world"));
    }

    #[test]
    fn escape_with_quotes() {
        let result = escape_env_value("say \"hi\"");
        // Should be wrapped in double quotes with internal quotes escaped
        assert!(result.starts_with('"'));
        assert!(result.ends_with('"'));
        assert!(result.contains("\\\""));
    }

    #[test]
    fn escape_with_hash() {
        let result = escape_env_value("val # comment");
        assert!(result.starts_with('"') && result.ends_with('"'));
        assert!(result.contains("val # comment"));
    }

    // ========================================================================
    // build_hurl_args tests
    // ========================================================================

    #[test]
    fn args_default_config() {
        let config = HurlConfig::default();
        let files = vec![PathBuf::from("test.hurl")];
        let args = build_hurl_args(&config, &files);

        // OutputConfig manual Default impl sets color=true
        assert!(args.contains(&"--color".to_string()));
        // Should contain the file at the end
        assert!(args.contains(&"test.hurl".to_string()));
        // Unset limits keep Hurl's defaults: no `--max-redirs 0` and friends.
        for opt in ["--connect-timeout", "--max-redirs", "--max-time"] {
            assert!(!args.contains(&opt.to_string()), "{opt} in {args:?}");
        }
    }

    /// Every key of settings.json turns into arguments the embedded Hurl accepts (a
    /// renamed Hurl flag, like `--ignore-asserts` → `--no-assert`, fails here).
    #[test]
    fn args_every_setting_is_a_flag_hurl_accepts() {
        // Hurl checks that the files it reads exist.
        let dir = std::env::temp_dir().join(format!("hurl-args-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let file = |name: &str| {
            let p = dir.join(name);
            fs::write(&p, "").unwrap();
            p.to_string_lossy().to_string()
        };
        let (ca, cert, key, netrc, cin) = (
            file("ca.pem"),
            file("c.pem"),
            file("k.pem"),
            file(".netrc"),
            file("in.txt"),
        );
        let input = file("test.hurl");
        let settings = json!({
            "http": {
                "awsSigv4": "aws:amz:eu-west-1:s3", "cacert": ca, "cert": cert,
                "compressed": true, "connectTimeout": 5, "connectTo": ["a:80:b:8080", "c:443:d:8443"],
                "digest": true, "headers": ["X-A: 1"], "httpVersion": "2-prior-knowledge",
                "insecure": true, "ipv4": true, "key": key, "limitRate": 1000,
                "location": true, "locationTrusted": true, "maxFilesize": 1000000, "maxRedirs": 3,
                "maxTime": 30, "negotiate": true, "noHeaders": ["User-Agent"], "noproxy": "localhost",
                "ntlm": true, "pathAsIs": true, "pinnedpubkey": "sha256//abc", "proxy": "p:3128",
                "proxyHeaders": ["Proxy-Authorization: Basic x"], "resolve": "e:80:127.0.0.1",
                "sslNoRevoke": true, "tlsMin": "1.2", "tlsMax": "1.3", "unixSocket": "/tmp/s",
                "user": "u:p", "userAgent": "ua"
            },
            "output": {
                "color": false, "curlExport": "c.txt", "errorFormat": "long", "includeHeaders": true,
                "noPretty": true, "outputFile": "o.txt", "verbosity": "brief", "failWithBody": true
            },
            "run": {
                "continueOnError": true, "delay": 100, "fromEntry": 1, "ignoreAsserts": true,
                "jobs": 2, "parallel": true, "repeat": 2, "retry": 1, "retryInterval": 200,
                "test": true, "toEntry": 2, "noJsonpathCoercion": true
            },
            "variables": { "inline": { "a": "1" }, "secrets": { "s": "x" } },
            "reports": { "html": "r", "json": "j", "junit": "j.xml", "tap": "t.tap" },
            "cookies": { "input": cin, "output": "out.txt", "enabled": false },
            "files": { "root": "." },
            "netrc": { "enabled": true, "file": netrc, "optional": true }
        });
        let config: HurlConfig = serde_json::from_value(settings).unwrap();
        let args = build_hurl_args(&config, &[PathBuf::from(&input)]);
        for flag in [
            "--digest",
            "--http2-prior-knowledge",
            "--no-header",
            "--proxy-header",
            "--tls-min",
            "--tls-max",
            "--verbosity",
            "--fail-with-body",
            "--no-assert",
            "--no-jsonpath-coercion",
            "--no-cookie-store",
        ] {
            assert!(
                args.contains(&flag.to_string()),
                "{flag} missing from {args:?}"
            );
        }
        assert_eq!(args.iter().filter(|a| *a == "--connect-to").count(), 2);
        assert_eq!(args.iter().filter(|a| *a == "--resolve").count(), 1);
        assert!(!args.contains(&"--cookie".to_string()));
        let argv = std::iter::once("hurl".to_string()).chain(args.iter().cloned());
        hurl_embedded::check_args(argv).unwrap_or_else(|e| panic!("Hurl refuses {args:?}: {e}"));

        // With the cookie engine on, the cookie files and the rest pass too.
        let mut config = config;
        config.cookies.enabled = None;
        let args = build_hurl_args(&config, &[PathBuf::from(&input)]);
        assert!(args.contains(&"--cookie".to_string()));
        let argv = std::iter::once("hurl".to_string()).chain(args.iter().cloned());
        hurl_embedded::check_args(argv).unwrap_or_else(|e| panic!("Hurl refuses {args:?}: {e}"));
    }

    /// A missing section means the same as an empty one, and neither changes how Hurl runs.
    #[test]
    fn args_same_with_missing_and_empty_sections() {
        let args = |settings: serde_json::Value| {
            let config: HurlConfig = serde_json::from_value(settings).unwrap();
            build_hurl_args(&config, &[PathBuf::from("test.hurl")])
        };
        let missing = args(json!({}));
        assert_eq!(missing, args(json!({"http": {}, "run": {}})));
        for flag in ["--location", "--retry-interval", "--repeat", "--jobs"] {
            assert!(
                !missing.contains(&flag.to_string()),
                "{flag} in {missing:?}"
            );
        }
        assert!(!args(json!({"http": {"maxTime": 30}})).contains(&"--location".to_string()));
        assert!(args(json!({"http": {"location": true}})).contains(&"--location".to_string()));
    }

    #[test]
    fn args_insecure() {
        let mut config = HurlConfig::default();
        config.http.insecure = true;
        let files = vec![PathBuf::from("test.hurl")];
        let args = build_hurl_args(&config, &files);

        assert!(args.contains(&"--insecure".to_string()));
    }

    #[test]
    fn a_profile_turns_insecure_on_and_off() {
        let config = |project: bool, profile: Value| -> HurlConfig {
            let mut c: HurlConfig = serde_json::from_value(
                json!({"http": {"insecure": project}, "profiles": {"p": profile}}),
            )
            .unwrap();
            c.apply_profile("p").unwrap();
            c
        };
        assert!(config(false, json!({"insecure": true})).http.insecure);
        assert!(!config(true, json!({"insecure": false})).http.insecure);
        assert!(config(true, json!({})).http.insecure);
        assert!(!config(false, json!({})).http.insecure);
    }

    #[test]
    fn args_with_variables() {
        let mut config = HurlConfig::default();
        config.variables.inline.insert(
            "name".to_string(),
            serde_json::Value::String("value".to_string()),
        );
        let files = vec![PathBuf::from("test.hurl")];
        let args = build_hurl_args(&config, &files);

        assert!(args.contains(&"--variable".to_string()));
        assert!(args.contains(&"name=value".to_string()));
    }

    // ========================================================================
    // compute_content_hash tests
    // ========================================================================

    #[test]
    fn hash_deterministic() {
        let input = "GET https://example.com\nHTTP 200\n";
        let hash1 = compute_content_hash(input);
        let hash2 = compute_content_hash(input);
        assert_eq!(hash1, hash2);
    }

    #[test]
    fn hash_different() {
        let hash1 = compute_content_hash("GET https://example.com\nHTTP 200\n");
        let hash2 = compute_content_hash("POST https://example.com\nHTTP 201\n");
        assert_ne!(hash1, hash2);
    }
}

// ============================================================================
// Structured JSON results (`--json`)
// ============================================================================

/// Version of the `--json` document. Bump when a field changes meaning or is removed.
const JSON_RESULTS_VERSION: u32 = 1;

/// Builds the `--json` document from Hurl's JSON report in `report_dir`: Hurl's own
/// schema (entries, calls, asserts, captures, timings, cookies) with each stored
/// response body inlined as `bodyText` (UTF-8) or `bodyBase64`, and each file's run log
/// ([`runlog`]) as `log`.
fn json_results(
    report_dir: &Path,
    exit_code: i32,
    logs: &BTreeMap<String, Value>,
) -> Result<Value> {
    let report_path = report_dir.join("report.json");
    let mut files = match fs::read_to_string(&report_path) {
        Ok(content) => serde_json::from_str::<Value>(&content)
            .with_context(|| format!("Invalid Hurl JSON report: {}", report_path.display()))?,
        // No report means Hurl stopped before running anything (for example a parse error).
        Err(_) => Value::Array(Vec::new()),
    };
    if let Value::Array(files) = &mut files {
        for file in files {
            inline_bodies(file, report_dir);
            if let Some(log) = file["filename"].as_str().and_then(|f| logs.get(f)) {
                file["log"] = log.clone();
            }
        }
    }
    Ok(serde_json::json!({
        "version": JSON_RESULTS_VERSION,
        "exitCode": exit_code,
        "files": files,
    }))
}

/// The most of one response body that `--json` carries (`bodyTruncated` then holds the
/// full size in bytes).
const INLINE_BODY_LIMIT: usize = 32 * 1024 * 1024;

/// Replaces `response.body` paths with the body content in every call of `file`.
fn inline_bodies(file: &mut Value, report_dir: &Path) {
    let Some(entries) = file.get_mut("entries").and_then(Value::as_array_mut) else {
        return;
    };
    for call in entries
        .iter_mut()
        .filter_map(|e| e.get_mut("calls").and_then(Value::as_array_mut))
        .flatten()
    {
        let Some(response) = call.get_mut("response").and_then(Value::as_object_mut) else {
            continue;
        };
        let Some(Value::String(rel)) = response.remove("body") else {
            continue;
        };
        let Ok(mut bytes) = fs::read(report_dir.join(&rel)) else {
            continue;
        };
        // An editor can't show hundreds of MB in one document: keep the start.
        if bytes.len() > INLINE_BODY_LIMIT {
            response.insert("bodyTruncated".into(), Value::from(bytes.len()));
            bytes.truncate(INLINE_BODY_LIMIT);
            // Don't cut a UTF-8 character in two (that would turn the text into bytes).
            if let Err(e) = std::str::from_utf8(&bytes) {
                if e.error_len().is_none() {
                    bytes.truncate(e.valid_up_to());
                }
            }
        }
        match String::from_utf8(bytes) {
            Ok(text) => {
                response.insert("bodyText".into(), Value::String(text));
            }
            Err(e) => {
                use base64::Engine;
                let b64 = base64::engine::general_purpose::STANDARD.encode(e.as_bytes());
                response.insert("bodyBase64".into(), Value::String(b64));
            }
        }
    }
}

#[cfg(test)]
mod cache_v2_tests {
    use super::*;

    #[test]
    fn suite_summary_lists_each_file_and_the_totals() {
        let report = vec![
            serde_json::json!({"filename": "a.hurl", "success": true, "time": 12,
                "entries": [{"line": 1, "asserts": []}, {"line": 5, "asserts": []}]}),
            serde_json::json!({"filename": "/w/api/b.hurl", "success": false, "time": 30,
                "entries": [{"line": 1, "asserts": [{"success": true}]},
                            {"line": 7, "asserts": [{"success": false}]}]}),
        ];
        let files = [
            PathBuf::from("a.hurl"),
            PathBuf::from("api/b.hurl"),
            PathBuf::from("c.hurl"),
        ];
        let text = suite_summary(&files, &report, 50, None);
        assert!(
            text.contains("\u{2713} a.hurl: passed (2 requests, 12 ms)"),
            "{text}"
        );
        assert!(
            text.contains("\u{2717} api/b.hurl: failed (2 requests, 30 ms, line 7)"),
            "{text}"
        );
        assert!(text.contains("c.hurl: did not run"), "{text}");
        assert!(
            text.ends_with("3 files, 4 requests: 1 passed, 1 failed, 1 did not run (50 ms)\n"),
            "{text}"
        );
    }

    #[test]
    fn variable_uses_name_their_layer() {
        let lines = [
            "POST {{host}}/users/{{user_id}}",
            "Authorization: Bearer {{token}}",
            "# {{commented}}",
            "X-Id: {{newUuid}}",
            "X-Who: {{missing}} {{host}}",
        ];
        let mut dynamic = BTreeMap::new();
        dynamic.insert("user_id".to_string(), "capture (request 1)".to_string());
        let mut sources = BTreeMap::new();
        sources.insert("host".to_string(), "profile dev".to_string());
        sources.insert("token".to_string(), "secret".to_string());
        sources.insert("user_id".to_string(), ".hurl/.env.cache".to_string());
        let got: Vec<(String, String)> = variable_uses(&lines, &dynamic, &sources)
            .into_iter()
            .map(|u| (u.name, u.source))
            .collect();
        let want: Vec<(String, String)> = [
            ("host", "profile dev"),
            ("user_id", "capture (request 1)"),
            ("token", "secret"),
            ("newUuid", "function"),
            ("missing", "undefined"),
        ]
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
        assert_eq!(got, want);
    }

    #[test]
    fn caches_the_sent_request() {
        let call = serde_json::json!({"request": {
            "method": "GET", "url": "https://x/a?b=1",
            "headers": [{"name": "Accept", "value": "*/*"}],
            "cookies": [], "query_string": [{"name": "b", "value": "1"}]
        }});
        let sent = cached_request(&call).unwrap();
        assert_eq!(sent.method, "GET");
        assert_eq!(sent.headers[0].name, "Accept");
        assert_eq!(sent.query[0].value, "1");
        assert!(sent.cookies.is_empty());
    }

    #[test]
    fn partial_runs_keep_the_other_entries() {
        let entry = |index: u32, status: u16, success: bool| EntryCacheResult {
            index,
            line: index * 10,
            end_line: index * 10 + 5,
            content_hash: format!("h{index}"),
            request: format!("GET /{index}"),
            success,
            status: Some(status),
            time_ms: 1,
            asserts: vec![],
            captures: vec![],
            response: None,
            started_at: None,
            finished_at: None,
            sent: None,
            variables: vec![],
            hooks: vec![],
            name: None,
            skipped: None,
            curl: None,
            profile: None,
        };
        let file = |entries: Vec<EntryCacheResult>| HurlFileCache {
            version: CACHE_VERSION,
            hurl_version: String::new(),
            profile: None,
            file: "a.hurl".into(),
            timestamp: String::new(),
            success: true,
            time_ms: 1,
            entries,
        };
        let previous = file(vec![
            entry(1, 200, true),
            entry(2, 500, false),
            entry(3, 200, true),
        ]);
        let mut current = file(vec![entry(2, 201, true)]);
        merge_previous_entries(&mut current, previous.clone(), Some(2), Some(2));
        let got: Vec<(u32, Option<u16>)> = current
            .entries
            .iter()
            .map(|e| (e.index, e.status))
            .collect();
        assert_eq!(got, vec![(1, Some(200)), (2, Some(201)), (3, Some(200))]);
        assert!(current.success);

        // A whole-file run that stopped at request 2: request 3 didn't run, so its old pass
        // is gone. Up to request 2 (--to-line): request 3 keeps its result.
        let mut current = file(vec![entry(1, 200, true), entry(2, 500, false)]);
        merge_previous_entries(&mut current, previous.clone(), None, None);
        assert_eq!(current.entries.len(), 2);
        let mut current = file(vec![entry(1, 200, true)]);
        merge_previous_entries(&mut current, previous, None, Some(2));
        let got: Vec<u32> = current.entries.iter().map(|e| e.index).collect();
        assert_eq!(got, vec![1, 3]);
    }

    #[test]
    fn cache_path_mirrors_the_source_tree() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("users")).unwrap();
        std::fs::write(root.join("users/login.hurl"), "GET http://x\n").unwrap();
        let p = cache_path_for(root, &root.join("users/login.hurl"));
        assert_eq!(p, root.join(".hurl/cache/users/login.hurl.json"));
        let rel = cache_path_for(root, Path::new("users/login.hurl"));
        assert!(
            rel.ends_with(".hurl/cache/users/login.hurl.json"),
            "{}",
            rel.display()
        );
    }

    #[test]
    fn caches_json_bodies_as_json_and_headers() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join("store")).unwrap();
        std::fs::write(tmp.path().join("store/b.json"), r#"{"id":7,"tags":["a"]}"#).unwrap();
        let call = serde_json::json!({"response": {"status": 200,
            "headers": [{"name": "Content-Type", "value": "application/json"}],
            "body": "store/b.json"}});
        let r = cached_response(&call, tmp.path()).unwrap();
        assert_eq!(r.content_type.as_deref(), Some("application/json"));
        assert_eq!(r.body, Some(serde_json::json!({"id": 7, "tags": ["a"]})));
    }
}

#[cfg(test)]
mod required_secret_tests {
    use super::*;

    #[test]
    fn reports_only_unset_required_secrets() {
        let mut v = VariablesConfig {
            required_secrets: vec!["a".into(), "b".into(), "c".into()],
            ..Default::default()
        };
        v.secrets.insert("a".into(), "x".into());
        let missing = missing_required_secrets(&v, |k| k == "HURL_SECRET_b");
        assert_eq!(missing, vec!["c".to_string()]);
    }

    #[test]
    fn parses_required_secrets_from_json() {
        let v: VariablesConfig = serde_json::from_str(r#"{"requiredSecrets":["token"]}"#).unwrap();
        assert_eq!(v.required_secrets, vec!["token".to_string()]);
    }
}

#[cfg(test)]
mod json_results_tests {
    use super::*;

    #[test]
    fn inlines_text_and_binary_bodies() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join("store")).unwrap();
        fs::write(dir.path().join("store/a"), "{\"ok\":true}").unwrap();
        fs::write(dir.path().join("store/b"), [0xff, 0x00]).unwrap();
        let report = serde_json::json!([{
            "filename": "t.hurl",
            "entries": [{"index": 1, "line": 1, "calls": [
                {"response": {"status": 200, "body": "store/a"}},
                {"response": {"status": 200, "body": "store/b"}}
            ]}]
        }]);
        fs::write(dir.path().join("report.json"), report.to_string()).unwrap();

        let doc = json_results(dir.path(), 0, &BTreeMap::new()).unwrap();
        assert_eq!(doc["version"], 1);
        assert_eq!(doc["exitCode"], 0);
        let calls = &doc["files"][0]["entries"][0]["calls"];
        assert_eq!(calls[0]["response"]["bodyText"], "{\"ok\":true}");
        assert_eq!(calls[1]["response"]["bodyBase64"], "/wA=");
        assert!(calls[0]["response"].get("body").is_none());
    }

    #[test]
    fn missing_report_gives_empty_files() {
        let dir = tempfile::tempdir().unwrap();
        let doc = json_results(dir.path(), 2, &BTreeMap::new()).unwrap();
        assert_eq!(doc["files"], serde_json::json!([]));
        assert_eq!(doc["exitCode"], 2);
    }
}

#[cfg(test)]
mod redact_tests {
    use super::*;

    #[test]
    fn masks_echoed_secrets_but_keeps_captures() {
        let dir = tempfile::tempdir().unwrap();
        let report = serde_json::json!([{ "entries": [{
            "captures": [{ "name": "token", "value": "s3cret" }],
            "calls": [{ "response": {
                "headers": [{ "name": "X-Echo", "value": "key s3cret" },
                    { "name": "Authorization", "value": "Basic dTpzM2NyZXQ=" }],
                "body": "store/1.txt"
            }}],
            "curl_cmd": "curl --data 'pw=p%26a%20ss'"
        }]}]);
        fs::write(dir.path().join("report.json"), report.to_string()).unwrap();
        fs::create_dir_all(dir.path().join("store")).unwrap();
        fs::write(dir.path().join("store/1.txt"), "{\"key\":\"s3cret\"}").unwrap();
        let mut secrets = BTreeMap::new();
        secrets.insert("API_KEY".to_string(), "s3cret".to_string());
        secrets.insert("PW".to_string(), "p&a ss".to_string());

        redact_report(dir.path(), &secrets);

        let doc: Value =
            serde_json::from_str(&fs::read_to_string(dir.path().join("report.json")).unwrap())
                .unwrap();
        let entry = &doc[0]["entries"][0];
        assert_eq!(
            entry["calls"][0]["response"]["headers"][0]["value"],
            "key ***"
        );
        assert_eq!(
            entry["calls"][0]["response"]["headers"][1]["value"],
            "Basic ***"
        );
        assert_eq!(entry["curl_cmd"], "curl --data 'pw=***'");
        assert_eq!(entry["captures"][0]["value"], "s3cret");
        assert_eq!(
            fs::read_to_string(dir.path().join("store/1.txt")).unwrap(),
            "{\"key\":\"***\"}"
        );
    }
}

#[cfg(test)]
mod curl_jar_tests {
    use super::*;

    #[test]
    fn curl_commands_read_the_project_jar_not_the_runs_copy() {
        let curl = "curl --header 'A: 1' --cookie /tmp/hurl-runner-x/cookies.txt 'http://h/'";
        assert_eq!(
            curl_cookie_option(
                curl,
                "/tmp/hurl-runner-x/cookies.txt",
                Some("/p/.hurl/cache/cookies.txt")
            ),
            "curl --header 'A: 1' --cookie /p/.hurl/cache/cookies.txt 'http://h/'"
        );
        assert_eq!(
            curl_cookie_option(
                curl,
                "/tmp/hurl-runner-x/cookies.txt",
                Some("/my p/cookies.txt")
            ),
            "curl --header 'A: 1' --cookie '/my p/cookies.txt' 'http://h/'"
        );
        assert_eq!(
            curl_cookie_option(curl, "/tmp/hurl-runner-x/cookies.txt", None),
            "curl --header 'A: 1' 'http://h/'"
        );
    }

    #[test]
    fn cookies_hurl_put_inline_are_not_sent_twice() {
        let curl = "curl --cookie 'session=abc123' --cookie /tmp/r/cookies.txt 'http://h/'";
        assert_eq!(
            curl_cookie_option(
                curl,
                "/tmp/r/cookies.txt",
                Some("/p/.hurl/cache/cookies.txt")
            ),
            "curl --cookie 'session=abc123' 'http://h/'"
        );
    }
}

#[cfg(test)]
mod env_cache_tests {
    use super::*;

    fn capture(name: &str, value: &str, literal: bool) -> CaptureResult {
        CaptureResult {
            name: name.into(),
            value: value.into(),
            literal,
        }
    }

    #[test]
    fn cached_values_read_back_as_captured_and_multiline_ones_are_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join(".hurl/.env.cache");
        fs::create_dir_all(cache.parent().unwrap()).unwrap();
        // An earlier version wrote a value over two lines, which stopped every run.
        fs::write(&cache, "old=1\nbroken=\"line1\nline2\"\n").unwrap();
        update_env_cache(
            &cache,
            &[
                capture("q", r#"say "hi" \ back"#, false),
                capture("zero", "007", false),
                capture("n", "42", true),
                capture("v", "a\nb", false),
            ],
            &BTreeSet::new(),
        )
        .unwrap();
        let text = fs::read_to_string(&cache).unwrap();
        assert!(!text.contains("broken") && !text.contains("v="), "{text}");
        let hurl = dotenv::to_hurl(&cache, &text).unwrap();
        assert!(hurl.contains("old=1\n"), "{hurl}");
        assert!(hurl.contains("q=\"say \"hi\" \\ back\"\n"), "{hurl}");
        assert!(hurl.contains("zero=\"007\"\n"), "{hurl}");
        assert!(hurl.contains("n=42\n"), "{hurl}");
    }

    #[test]
    fn redacted_captures_leave_the_cache() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join(".env.cache");
        fs::write(&cache, "a=1\ntoken=\"t0k\"\nold=\"***\"\n").unwrap();
        let unsaved = BTreeSet::from(["token".to_string()]);
        update_env_cache(&cache, &[], &unsaved).unwrap();
        let text = fs::read_to_string(&cache).unwrap();
        let kept: Vec<&str> = text.lines().filter(|l| l.contains('=')).collect();
        assert_eq!(kept, ["a=1"]);
    }

    #[test]
    fn runs_at_the_same_time_keep_each_others_captures() {
        let dir = tempfile::tempdir().unwrap();
        let cache = dir.path().join(".env.cache");
        let threads: Vec<_> = (0..16)
            .map(|i| {
                let cache = cache.clone();
                std::thread::spawn(move || {
                    update_env_cache(
                        &cache,
                        &[capture(&format!("v{i}"), "x", false)],
                        &BTreeSet::new(),
                    )
                    .unwrap()
                })
            })
            .collect();
        threads.into_iter().for_each(|t| t.join().unwrap());
        let text = fs::read_to_string(&cache).unwrap();
        assert_eq!(
            text.lines().filter(|l| l.starts_with('v')).count(),
            16,
            "{text}"
        );
    }
}

#[cfg(test)]
mod workspace_tests {
    use super::*;
    use serde_json::json;

    fn write(root: &Path, files: &[(&str, &str)]) {
        for (name, body) in files {
            let p = root.join(name);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, body).unwrap();
        }
    }

    #[test]
    fn a_projects_own_env_wins_over_workspace_settings() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().canonicalize().unwrap();
        write(
            &ws,
            &[
                (".hurl/.env", "shared=ws\n"),
                ("orders/.hurl/.env", "user=thomas o'neil\n"),
                ("orders/.hurl/settings.json", "{}"),
            ],
        );
        let mut config = HurlConfig::default();
        for (k, v) in [("user", "thomas"), ("region", "eu"), ("own", "x")] {
            config.variables.inline.insert(k.into(), json!(v));
        }
        let ws_settings = ws.join(".hurl/settings.json");
        config
            .inline_origins
            .insert("user".into(), ws_settings.clone());
        config.inline_origins.insert("region".into(), ws_settings);
        // The project's own settings stay above its own .env.
        config
            .inline_origins
            .insert("own".into(), ws.join("orders/.hurl/settings.json"));
        write(
            &ws,
            &[("orders/.hurl/.env.local", "own=from-env\nregion=\n")],
        );
        let env = [
            ws.join(".hurl/.env"),
            ws.join("orders/.hurl/.env"),
            ws.join("orders/.hurl/.env.local"),
        ];
        shadow_inline_by_nearer_env(&mut config, &env);
        assert!(!config.variables.inline.contains_key("user"));
        assert!(!config.variables.inline.contains_key("region"));
        assert_eq!(config.variables.inline["own"], json!("x"));
    }

    #[test]
    fn helpers_called_with_vars_are_not_run_on_their_own() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().canonicalize().unwrap();
        write(
            &ws,
            &[
                (".git/HEAD", ""),
                (".hurl/scripts/relogin.js", "export function onError({ hurl }) { hurl.run(\"login.hurl\"); }\n"),
                ("orders/.hurl/scripts/loop.js", "export async function after({ hurl }) {\n  for (const id of [1, 2]) hurl.run(\"item.hurl\", { vars: { id }, key: id });\n}\n"),
                ("orders/orders.hurl", "# @after loop.js\n# @onError relogin.js\nGET http://x/orders\n"),
                ("orders/item.hurl", "GET http://x/items/{{ id }}\n"),
                ("orders/login.hurl", "POST http://x/login\n"),
            ],
        );
        let files: Vec<PathBuf> = ["orders.hurl", "item.hurl", "login.hurl"]
            .iter()
            .map(PathBuf::from)
            .collect();
        let helpers = called_helpers(&files, &ws.join("orders"));
        assert_eq!(
            helpers.into_iter().collect::<Vec<_>>(),
            vec![ws.join("orders/item.hurl")]
        );
    }

    #[test]
    fn projects_inherit_the_workspaces_scripts() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path().canonicalize().unwrap();
        write(
            &ws,
            &[
                (".git/HEAD", ""),
                (".hurl/scripts/stamp.js", ""),
                ("orders/.hurl/settings.json", "{}"),
            ],
        );
        assert_eq!(
            levels::inherited_script_dirs(&ws.join("orders")),
            vec![ws.join(".hurl/scripts")]
        );
        assert!(levels::inherited_script_dirs(&ws).is_empty());
    }
}

#[cfg(test)]
mod failed_capture_tests {
    use super::*;

    #[test]
    fn a_capture_that_got_nothing_fails_its_request() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("f.hurl");
        fs::write(
            &file,
            "GET http://h/a\nHTTP 200\n\nGET http://h/b\nHTTP 200\n[Captures]\nid: jsonpath \"$.id\"\netag: header \"ETag\"\n\nGET http://h/c\nHTTP 200\n",
        )
        .unwrap();
        let report = serde_json::json!([{
            "filename": file.display().to_string(),
            "success": false,
            "entries": [
                {"index": 1, "line": 1, "captures": [], "asserts": [{"line": 2, "success": true}]},
                {"index": 2, "line": 4, "captures": [{"name": "id", "value": 1}], "asserts": [{"line": 5, "success": true}]}
            ]
        }]);
        fs::write(dir.path().join("report.json"), report.to_string()).unwrap();
        flag_failed_captures(dir.path());
        let doc: Value =
            serde_json::from_str(&fs::read_to_string(dir.path().join("report.json")).unwrap())
                .unwrap();
        let asserts = doc[0]["entries"][1]["asserts"].as_array().unwrap();
        assert_eq!(asserts.len(), 2, "{asserts:?}");
        assert_eq!(asserts[1]["line"], 8);
        assert_eq!(asserts[1]["success"], false);
        assert!(asserts[1]["message"]
            .as_str()
            .unwrap()
            .starts_with("Capture etag failed"));
        assert_eq!(doc[0]["entries"][0]["asserts"].as_array().unwrap().len(), 1);
    }

    #[test]
    fn run_folders_ignore_themselves_and_keep_an_existing_gitignore() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join(".hurl/cache");
        create_private_dir(&dir).unwrap();
        let ignore = dir.join(".gitignore");
        assert_eq!(fs::read_to_string(&ignore).unwrap(), "*\n");
        fs::write(&ignore, "*.json\n").unwrap();
        create_private_dir(&dir).unwrap();
        assert_eq!(fs::read_to_string(&ignore).unwrap(), "*.json\n");
    }
}
