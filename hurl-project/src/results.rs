//! The last result of each request, which a run leaves in `.hurl/cache/` for editors,
//! scripts (`steps.from()`) and agents: the format of the files and where they are.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// Cached results for a single hurl file.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct FileResults {
    /// Cache format version (see `VERSION`)
    #[serde(default)]
    pub version: u32,
    /// Hurl version that produced the results
    #[serde(default)]
    pub hurl_version: String,
    /// Profile the run used, if any
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// Original file path
    pub file: String,
    /// When the cache was created
    pub timestamp: String,
    /// Whether all entries succeeded
    pub success: bool,
    /// Total execution time in ms
    pub time_ms: u64,
    /// Results for each entry
    pub entries: Vec<EntryResult>,
}

/// Cached results for a single entry (HTTP request).
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct EntryResult {
    /// Entry index (1-based)
    pub index: u32,
    /// Profile of the run that sent this request: a partial run keeps the results of
    /// earlier ones, which may have used another
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// Line number where entry starts
    pub line: u32,
    /// Line number where entry ends (exclusive)
    #[serde(default)]
    pub end_line: u32,
    /// Hash of entry content for cache invalidation
    #[serde(default)]
    pub content_hash: String,
    /// HTTP method and URL
    pub request: String,
    /// Whether entry succeeded
    pub success: bool,
    /// Response status code
    pub status: Option<u16>,
    /// Execution time in ms
    pub time_ms: u64,
    /// Assertion results
    pub asserts: Vec<AssertResult>,
    /// Captured variables
    pub captures: Vec<CaptureResult>,
    /// Last response of the entry (secrets already redacted by Hurl)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub response: Option<Response>,
    /// When the entry's first call started and its last call ended (UTC, from Hurl).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub finished_at: Option<String>,
    /// The request as sent on the last call: resolved URL, headers, query and cookies
    /// (secrets redacted by Hurl). Hurl's report has no request body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sent: Option<Request>,
    /// Variables the entry's text uses and the layer each value came from (no values).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<VariableUse>,
    /// What each JavaScript hook of the entry did: variables set, tests, logs, errors.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub hooks: Vec<Value>,
    /// The request's `# @name`, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Why a hook or an `onError` handler skipped the request; it then counts as passed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub skipped: Option<String>,
    /// The request as a cURL command line (secrets redacted), for "Copy as cURL" later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub curl: Option<String>,
}

/// The resolved request of an entry's last call.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Request {
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub headers: Vec<Header>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub query: Vec<Header>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub cookies: Vec<Header>,
}

/// A `{{name}}` an entry uses and where its value came from.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct VariableUse {
    pub name: String,
    /// `secret`, `profile <name>`, `settings.json`, a variables file path, `env
    /// HURL_VARIABLE_<name>`, `capture (request N)`, `hook <script> (request N)`,
    /// `function`, or `undefined`.
    pub source: String,
}

/// Version of the `.hurl/cache/*.json` format. 2 adds `version`, `hurl_version`,
/// `profile` and per-entry `response`, and mirrors the source path under `cache/`.
/// 3 adds per-entry `started_at`, `finished_at`, `sent`, `variables` and `hooks`, and a
/// run of some requests keeps the latest results of the others.
pub const VERSION: u32 = 3;

/// The response of an entry's last call, kept for editor completion and viewers.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Response {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content_type: Option<String>,
    #[serde(default)]
    pub headers: Vec<Header>,
    /// JSON bodies as JSON, other UTF-8 bodies as a string; binary or oversized bodies are left out.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub body: Option<Value>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Header {
    pub name: String,
    pub value: String,
}

/// Result of a single assertion.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct AssertResult {
    /// Line number of the assertion
    pub line: u32,
    /// Whether assertion passed
    pub success: bool,
    /// Error message if failed; for a hook test, also when it passed
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// For a hook `test()`: its name (the line is the hook's `# @before`/`# @after`)
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub test: Option<String>,
}

/// Result of a capture.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct CaptureResult {
    pub name: String,
    pub value: String,
    /// A number, boolean or null (not text): cached unquoted so it keeps its type.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub literal: bool,
}

/// Where the cache for `hurl_file` lives: its path relative to the project root,
/// mirrored under `.hurl/cache/`, so files with the same name in different folders differ.
pub fn path_for(root: &Path, hurl_file: &Path) -> PathBuf {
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

/// What tells whether a request changed since it ran: a hash of its lines.
pub fn content_hash(content: &str) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    content.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

impl FileResults {
    /// The results of `file` in the project at `root`, or `None` when it never ran.
    pub fn read(root: &Path, file: &Path) -> Option<Self> {
        let text = std::fs::read_to_string(path_for(root, file)).ok()?;
        serde_json::from_str(&text).ok()
    }
}

impl EntryResult {
    /// Whether the request still reads as it did when it ran. `lines` are the file's now.
    pub fn is_current(&self, lines: &[&str]) -> bool {
        let (start, end) = (self.line as usize, self.end_line as usize);
        if self.content_hash.is_empty() || start == 0 || end == 0 {
            return start <= lines.len();
        }
        let end = (end - 1).min(lines.len());
        let text = lines.get(start - 1..end);
        text.is_some_and(|t| content_hash(&t.join("\n")) == self.content_hash)
    }
}
