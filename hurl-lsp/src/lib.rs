//! Hurl Language Server
//!
//! A professional-grade LSP for Hurl files providing:
//! - Completions (methods, sections, status codes, variables, headers, predicates, filters)
//! - Snippets (common request patterns, captures, asserts)
//! - Hover (variables, HTTP status codes, queries, predicates)
//! - Diagnostics (syntax errors via hurl_core parser)
//! - Go to Definition (variables to .env, hurl.config, or [Captures])
//! - Find References (from .env to .hurl files)
//! - Document Symbols (outline of HTTP requests)
//! - Formatting (in-process via the hurlfmt crate)
//!
//! # Performance
//!
//! Optimized with jemalloc, lazy statics, and memchr SIMD search.

mod body_format;
pub mod hurl_spec;
mod jsonc;
mod payloads;
pub mod query_params;
mod script_hooks;
mod semantic;
pub mod settings_file;
pub mod spec;

use dashmap::DashMap;
use globwalk::GlobWalkerBuilder;
use hurl_core::parser;
use hurl_core::types::ToSource;
use hurl_script::profile_files::{capture_file, capture_file_name};
use once_cell::sync::Lazy;
use quick_xml::events::Event;
use quick_xml::Reader;
use regex::Regex;
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use tower_lsp::jsonrpc::Result;
use tower_lsp::lsp_types::*;
use tower_lsp::{Client, LanguageServer, LspService, Server};

/// Language server progress, at `debug` (set `HURL_TOOLS_LOG=hurl_lsp=debug`).
fn log(msg: &str) {
    tracing::debug!(target: "hurl_lsp", "{msg}");
}

/// Byte offset in `line` of the LSP column `character` (UTF-16 code units), on a char
/// boundary and clamped to the line's end. Slicing a line with the raw column panics on
/// any line with a non-ASCII character before the cursor.
fn byte_col(line: &str, character: u32) -> usize {
    let mut units = 0usize;
    for (i, c) in line.char_indices() {
        if units >= character as usize {
            return i;
        }
        units += c.len_utf16();
    }
    line.len()
}

/// The LSP column (UTF-16 code units) of byte offset `byte` in `line`.
fn utf16_col(line: &str, byte: usize) -> u32 {
    let mut b = byte.min(line.len());
    while !line.is_char_boundary(b) {
        b -= 1;
    }
    line[..b].encode_utf16().count() as u32
}

// ============================================================================
// Constants
// ============================================================================

const MAX_SEARCH_DEPTH: usize = 4;

/// Pre-compiled regex for variable references - compiled once at first use.
static VAR_REGEX: Lazy<Regex> =
    // Hurl: `{{ name }}`, spaces allowed, names of letters, digits, `_` and `-`.
    Lazy::new(|| Regex::new(r"\{\{\s*([\w-]+)\s*\}\}").unwrap());

/// Environment file patterns to search for variables.
const ENV_FILE_PATTERNS: &[&str] = &[".hurl/.env", ".hurl/.env.local", ".hurl/.env.*"];

const HTTP_METHODS: &[&str] = &[
    "GET", "POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS", "CONNECT", "TRACE",
];

const REQUEST_SECTIONS: &[(&str, &str)] = &[
    ("[QueryStringParams]", "Query string parameters (full name)"),
    ("[Query]", "Query string parameters"),
    ("[FormParams]", "Form parameters (full name)"),
    (
        "[Form]",
        "Form parameters (application/x-www-form-urlencoded)",
    ),
    ("[MultipartFormData]", "Multipart form data (full name)"),
    ("[Multipart]", "Multipart form data for file uploads"),
    ("[Cookies]", "Request cookies"),
    ("[Options]", "Request options (retry, delay, etc.)"),
    ("[BasicAuth]", "Basic authentication credentials"),
];

const RESPONSE_SECTIONS: &[(&str, &str)] = &[
    ("[Captures]", "Capture values from response for reuse"),
    ("[Asserts]", "Assert conditions on response"),
];

// Cookie attributes for cookie queries
const COOKIE_ATTRIBUTES: &[(&str, &str)] = &[
    ("[Value]", "Cookie value (default)"),
    ("[Expires]", "Expiration date"),
    ("[Max-Age]", "Max age in seconds"),
    ("[Domain]", "Cookie domain"),
    ("[Path]", "Cookie path"),
    ("[Secure]", "Secure flag (boolean)"),
    ("[HttpOnly]", "HttpOnly flag (boolean)"),
    ("[SameSite]", "SameSite policy (Strict, Lax, None)"),
];

// Certificate attributes
const CERTIFICATE_ATTRIBUTES: &[(&str, &str)] = &[
    ("Subject", "Certificate subject (CN, O, etc.)"),
    ("Issuer", "Certificate issuer"),
    ("Start-Date", "Certificate validity start"),
    ("Expire-Date", "Certificate expiration date"),
    ("Serial-Number", "Certificate serial number"),
    ("Subject-Alt-Name", "Certificate subject alternative names"),
    ("Value", "Certificate in PEM format"),
];

// Comprehensive HTTP status codes
const HTTP_STATUS_CODES: &[(u16, &str, &str)] = &[
    // 1xx Informational
    (
        100,
        "Continue",
        "Server received request headers, client should proceed",
    ),
    (
        101,
        "Switching Protocols",
        "Server is switching protocols as requested",
    ),
    (
        102,
        "Processing",
        "Server is processing the request (WebDAV)",
    ),
    (
        103,
        "Early Hints",
        "Preload resources while server prepares response",
    ),
    // 2xx Success
    (200, "OK", "Request succeeded"),
    (201, "Created", "Resource created successfully"),
    (202, "Accepted", "Request accepted for processing"),
    (
        203,
        "Non-Authoritative Information",
        "Response from transforming proxy",
    ),
    (204, "No Content", "Request succeeded, no content to return"),
    (205, "Reset Content", "Reset the document view"),
    (
        206,
        "Partial Content",
        "Partial resource returned (range request)",
    ),
    (207, "Multi-Status", "Multiple status codes (WebDAV)"),
    (
        208,
        "Already Reported",
        "Members already enumerated (WebDAV)",
    ),
    (226, "IM Used", "Response is delta encoding"),
    // 3xx Redirection
    (300, "Multiple Choices", "Multiple options for the resource"),
    (
        301,
        "Moved Permanently",
        "Resource moved permanently to new URL",
    ),
    (302, "Found", "Resource temporarily at different URL"),
    (303, "See Other", "Response at different URI (use GET)"),
    (
        304,
        "Not Modified",
        "Resource not modified since last request",
    ),
    (305, "Use Proxy", "Must access through proxy (deprecated)"),
    (
        307,
        "Temporary Redirect",
        "Temporarily at different URL (keep method)",
    ),
    (
        308,
        "Permanent Redirect",
        "Permanently at different URL (keep method)",
    ),
    // 4xx Client Errors
    (
        400,
        "Bad Request",
        "Server cannot process due to client error",
    ),
    (401, "Unauthorized", "Authentication required"),
    (402, "Payment Required", "Reserved for future use"),
    (403, "Forbidden", "Server refuses to authorize request"),
    (404, "Not Found", "Resource not found"),
    (
        405,
        "Method Not Allowed",
        "HTTP method not allowed for this resource",
    ),
    (406, "Not Acceptable", "No content matching Accept headers"),
    (
        407,
        "Proxy Authentication Required",
        "Proxy authentication needed",
    ),
    (
        408,
        "Request Timeout",
        "Server timed out waiting for request",
    ),
    (409, "Conflict", "Request conflicts with current state"),
    (410, "Gone", "Resource permanently removed"),
    (411, "Length Required", "Content-Length header required"),
    (
        412,
        "Precondition Failed",
        "Precondition in headers not met",
    ),
    (413, "Payload Too Large", "Request entity too large"),
    (414, "URI Too Long", "Request URI too long"),
    (415, "Unsupported Media Type", "Media type not supported"),
    (
        416,
        "Range Not Satisfiable",
        "Requested range not available",
    ),
    (417, "Expectation Failed", "Expect header cannot be met"),
    (418, "I'm a teapot", "I'm a teapot (RFC 2324)"),
    (
        421,
        "Misdirected Request",
        "Request directed to wrong server",
    ),
    (
        422,
        "Unprocessable Entity",
        "Request well-formed but semantic errors",
    ),
    (423, "Locked", "Resource is locked (WebDAV)"),
    (
        424,
        "Failed Dependency",
        "Request failed due to previous failure (WebDAV)",
    ),
    (
        425,
        "Too Early",
        "Server unwilling to risk processing replay",
    ),
    (
        426,
        "Upgrade Required",
        "Client should switch to different protocol",
    ),
    (428, "Precondition Required", "Request must be conditional"),
    (429, "Too Many Requests", "Rate limit exceeded"),
    (431, "Request Header Fields Too Large", "Headers too large"),
    (
        451,
        "Unavailable For Legal Reasons",
        "Blocked for legal reasons",
    ),
    // 5xx Server Errors
    (500, "Internal Server Error", "Generic server error"),
    (
        501,
        "Not Implemented",
        "Server does not support functionality",
    ),
    (502, "Bad Gateway", "Invalid response from upstream server"),
    (503, "Service Unavailable", "Server temporarily unavailable"),
    (504, "Gateway Timeout", "Upstream server timed out"),
    (
        505,
        "HTTP Version Not Supported",
        "HTTP version not supported",
    ),
    (
        506,
        "Variant Also Negotiates",
        "Transparent content negotiation loop",
    ),
    (
        507,
        "Insufficient Storage",
        "Server cannot store representation (WebDAV)",
    ),
    (508, "Loop Detected", "Infinite loop detected (WebDAV)"),
    (510, "Not Extended", "Further extensions required"),
    (
        511,
        "Network Authentication Required",
        "Network authentication needed",
    ),
];

// Common HTTP headers
// Headers sorted by popularity/frequency of use (most common first)
const COMMON_HEADERS: &[(&str, &str, &str, u8)] = &[
    // Most common request headers (priority 0)
    (
        "Content-Type",
        "MIME type of request body",
        "Content-Type: application/json",
        0,
    ),
    (
        "Authorization",
        "Authentication credentials",
        "Authorization: Bearer {{token}}",
        0,
    ),
    (
        "Accept",
        "Acceptable response content types",
        "Accept: application/json",
        0,
    ),
    // Common request headers (priority 1)
    (
        "Content-Length",
        "Size of request body in bytes",
        "Content-Length: 1234",
        1,
    ),
    (
        "Cookie",
        "HTTP cookies",
        "Cookie: session={{session_id}}",
        1,
    ),
    (
        "User-Agent",
        "Client identifier string",
        "User-Agent: Mozilla/5.0",
        1,
    ),
    ("Host", "Target host and port", "Host: api.example.com", 1),
    // Less common request headers (priority 2)
    (
        "Accept-Encoding",
        "Acceptable content encodings",
        "Accept-Encoding: gzip, deflate, br",
        2,
    ),
    (
        "Accept-Language",
        "Acceptable languages",
        "Accept-Language: en-US,en;q=0.9",
        2,
    ),
    (
        "Cache-Control",
        "Caching directives",
        "Cache-Control: no-cache",
        2,
    ),
    (
        "Origin",
        "Request origin for CORS",
        "Origin: https://example.com",
        2,
    ),
    (
        "Referer",
        "Previous page URL",
        "Referer: https://example.com/page",
        2,
    ),
    // Conditional headers (priority 3)
    (
        "If-Match",
        "Conditional request (ETag match)",
        "If-Match: \"abc123\"",
        3,
    ),
    (
        "If-Modified-Since",
        "Conditional request (modification date)",
        "If-Modified-Since: Sat, 01 Jan 2024 00:00:00 GMT",
        3,
    ),
    (
        "If-None-Match",
        "Conditional request (ETag no match)",
        "If-None-Match: \"abc123\"",
        3,
    ),
    (
        "Range",
        "Request specific byte range",
        "Range: bytes=0-1023",
        3,
    ),
    // Less common (priority 4)
    (
        "Accept-Charset",
        "Acceptable character sets",
        "Accept-Charset: utf-8",
        4,
    ),
    (
        "X-Requested-With",
        "Indicates AJAX request",
        "X-Requested-With: XMLHttpRequest",
        4,
    ),
    // Response headers for assertions (priority 5)
    (
        "Content-Disposition",
        "Attachment or inline display",
        "Content-Disposition: attachment",
        5,
    ),
    ("ETag", "Resource version identifier", "ETag: \"abc123\"", 5),
    ("Location", "Redirect target URL", "Location: /new-path", 5),
    (
        "Set-Cookie",
        "Set a cookie",
        "Set-Cookie: session=abc; HttpOnly",
        5,
    ),
    (
        "WWW-Authenticate",
        "Authentication method",
        "WWW-Authenticate: Bearer",
        5,
    ),
    (
        "X-RateLimit-Limit",
        "Rate limit ceiling",
        "X-RateLimit-Limit: 100",
        5,
    ),
    (
        "X-RateLimit-Remaining",
        "Remaining requests",
        "X-RateLimit-Remaining: 99",
        5,
    ),
];

// Content-Type values
const CONTENT_TYPES: &[(&str, &str)] = &[
    ("application/json", "JSON data"),
    ("application/xml", "XML data"),
    ("application/x-www-form-urlencoded", "Form data"),
    ("multipart/form-data", "File upload form"),
    ("text/plain", "Plain text"),
    ("text/html", "HTML document"),
    ("text/xml", "XML document"),
    ("application/javascript", "JavaScript"),
    ("application/octet-stream", "Binary data"),
    ("application/pdf", "PDF document"),
    ("image/png", "PNG image"),
    ("image/jpeg", "JPEG image"),
    ("image/gif", "GIF image"),
    ("image/svg+xml", "SVG image"),
];

// Accept-Encoding values
const ACCEPT_ENCODINGS: &[(&str, &str)] = &[
    ("gzip", "GNU zip compression"),
    ("deflate", "zlib deflate compression"),
    ("br", "Brotli compression"),
    ("identity", "No transformation"),
    ("*", "Any encoding"),
    ("gzip, deflate, br", "All common encodings"),
];

// Cache-Control values
const CACHE_CONTROLS: &[(&str, &str)] = &[
    ("no-cache", "Must revalidate before using cached copy"),
    ("no-store", "Don't cache the response"),
    ("max-age=0", "Treat as stale immediately"),
    ("max-age=3600", "Cache for 1 hour"),
    ("max-age=86400", "Cache for 1 day"),
    ("private", "Only cache in browser, not proxies"),
    ("public", "Can be cached by any cache"),
    ("must-revalidate", "Must revalidate when stale"),
    ("no-transform", "Don't transform the response"),
];

// Authorization schemes
const AUTH_SCHEMES: &[(&str, &str)] = &[
    ("Bearer ", "Bearer token (OAuth 2.0)"),
    ("Basic ", "Basic authentication (base64 encoded)"),
    ("Digest ", "Digest authentication"),
    ("NTLM ", "NTLM authentication (Windows)"),
    ("Negotiate ", "SPNEGO/Kerberos authentication"),
    ("AWS4-HMAC-SHA256 ", "AWS Signature Version 4"),
];

// Connection values
const CONNECTION_VALUES: &[(&str, &str)] = &[
    ("keep-alive", "Keep connection open for reuse"),
    ("close", "Close connection after response"),
    ("upgrade", "Request protocol upgrade"),
];

// Accept-Language common values
const ACCEPT_LANGUAGES: &[(&str, &str)] = &[
    ("en-US", "English (United States)"),
    ("en-GB", "English (United Kingdom)"),
    ("en", "English (generic)"),
    ("es", "Spanish"),
    ("fr", "French"),
    ("de", "German"),
    ("zh-CN", "Chinese (Simplified)"),
    ("zh-TW", "Chinese (Traditional)"),
    ("ja", "Japanese"),
    ("ko", "Korean"),
    ("pt-BR", "Portuguese (Brazil)"),
    ("ru", "Russian"),
    ("*", "Any language"),
    ("en-US,en;q=0.9", "English US preferred, any English"),
];

// Content-Disposition values
const CONTENT_DISPOSITIONS: &[(&str, &str)] = &[
    ("inline", "Display in browser"),
    ("attachment", "Download as file"),
    (
        "attachment; filename=\"file.txt\"",
        "Download with filename",
    ),
    ("form-data; name=\"field\"", "Form field data"),
    (
        "form-data; name=\"file\"; filename=\"upload.txt\"",
        "Form file upload",
    ),
];

// Snippets for common patterns
const SNIPPETS: &[(&str, &str, &str, &str)] = &[
    // Basic requests
    ("get", "GET Request", "GET ${1:https://api.example.com}\nHTTP ${2:200}\n", "Basic GET request with status assertion"),
    ("post-json", "POST JSON", "POST ${1:https://api.example.com}\nContent-Type: application/json\n{\n  \"${2:key}\": \"${3:value}\"\n}\nHTTP ${4:201}\n", "POST request with JSON body"),
    ("post-form", "POST Form", "POST ${1:https://api.example.com}\n[Form]\n${2:field}: ${3:value}\nHTTP ${4:200}\n", "POST request with form data"),
    ("post-multipart", "POST Multipart", "POST ${1:https://api.example.com}\n[Multipart]\n${2:file}: file,${3:path/to/file};\nHTTP ${4:200}\n", "POST request with file upload"),
    ("post-file", "POST File Body", "POST ${1:https://api.example.com}\nContent-Type: ${2:application/octet-stream}\nfile,${3:path/to/file.bin};\nHTTP ${4:200}\n", "POST request with file as body"),
    ("body-file", "File Body", "file,${1:path/to/file};\n", "Use file content as request body"),
    ("put", "PUT Request", "PUT ${1:https://api.example.com/resource/1}\nContent-Type: application/json\n{\n  \"${2:key}\": \"${3:value}\"\n}\nHTTP ${4:200}\n", "PUT request to update resource"),
    ("patch", "PATCH Request", "PATCH ${1:https://api.example.com/resource/1}\nContent-Type: application/json\n{\n  \"${2:key}\": \"${3:value}\"\n}\nHTTP ${4:200}\n", "PATCH request for partial update"),
    ("delete", "DELETE Request", "DELETE ${1:https://api.example.com/resource/1}\nHTTP ${2:204}\n", "DELETE request"),
    // Authentication
    ("auth-basic", "Basic Auth", "[BasicAuth]\n${1:username}: ${2:password}\n", "Basic authentication section"),
    ("auth-bearer", "Bearer Token", "Authorization: Bearer {{${1:token}}}\n", "Bearer token authorization header"),
    ("auth-api-key", "API Key Header", "${1:X-API-Key}: {{${2:api_key}}}\n", "API key authorization header"),
    // GraphQL
    ("graphql", "GraphQL Query", "POST ${1:https://api.example.com/graphql}\nContent-Type: application/json\n```graphql\n{\n  ${2:query} {\n    ${3:field}\n  }\n}\n```\nHTTP 200\n", "GraphQL query request"),
    ("graphql-mutation", "GraphQL Mutation", "POST ${1:https://api.example.com/graphql}\nContent-Type: application/json\n```graphql\nmutation {\n  ${2:createItem}(input: { ${3:field}: \"${4:value}\" }) {\n    ${5:id}\n  }\n}\n```\nHTTP 200\n", "GraphQL mutation request"),
    // Captures
    ("capture-json", "Capture JSONPath", "[Captures]\n${1:variable}: jsonpath \"${2:\\$.data.id}\"\n", "Capture value using JSONPath"),
    ("capture-header", "Capture Header", "[Captures]\n${1:variable}: header \"${2:Location}\"\n", "Capture response header value"),
    ("capture-cookie", "Capture Cookie", "[Captures]\n${1:session}: cookie \"${2:session_id}\"\n", "Capture cookie value"),
    ("capture-regex", "Capture Regex", "[Captures]\n${1:variable}: body regex /${2:id=(\\\\d+)}/\n", "Capture value using regex"),
    ("capture-xpath", "Capture XPath", "[Captures]\n${1:variable}: xpath \"${2://div[@id='content']}\"\n", "Capture value using XPath"),
    // Asserts
    ("assert-status", "Assert Status", "[Asserts]\nstatus == ${1:200}\n", "Assert HTTP status code"),
    ("assert-json", "Assert JSONPath", "[Asserts]\njsonpath \"${1:\\$.success}\" == ${2:true}\n", "Assert JSON value with JSONPath"),
    ("assert-contains", "Assert Contains", "[Asserts]\nbody contains \"${1:expected text}\"\n", "Assert body contains text"),
    ("assert-header", "Assert Header", "[Asserts]\nheader \"${1:Content-Type}\" contains \"${2:application/json}\"\n", "Assert response header"),
    ("assert-duration", "Assert Duration", "[Asserts]\nduration < ${1:1000}\n", "Assert response time in milliseconds"),
    ("assert-count", "Assert Count", "[Asserts]\njsonpath \"${1:\\$.items}\" count == ${2:10}\n", "Assert array length"),
    ("assert-exists", "Assert Exists", "[Asserts]\njsonpath \"${1:\\$.id}\" exists\n", "Assert value exists"),
    ("assert-type", "Assert Type", "[Asserts]\njsonpath \"${1:\\$.id}\" isInteger\n", "Assert value type"),
    ("assert-regex", "Assert Regex Match", "[Asserts]\nbody matches /${1:^\\\\d{4\\}-\\\\d{2\\}-\\\\d{2\\}\\$}/\n", "Assert body matches regex pattern"),
    ("assert-xpath", "Assert XPath", "[Asserts]\nxpath \"${1://title}\" == \"${2:Expected Title}\"\n", "Assert HTML/XML with XPath"),
    // Options
    ("options-retry", "Retry Options", "[Options]\nretry: ${1:3}\nretry-interval: ${2:1000}\n", "Configure retry behavior"),
    ("options-timeout", "Timeout Options", "[Options]\nconnect-timeout: ${1:10}\nmax-time: ${2:30}\n", "Configure timeouts"),
    ("options-follow", "Follow Redirects", "[Options]\nlocation: true\nmax-redirs: ${1:10}\n", "Follow HTTP redirects"),
    ("options-delay", "Delay Request", "[Options]\ndelay: ${1:1000}\n", "Add delay before request"),
    // Complete examples
    ("example-api", "API Test Example", "# ${1:API Test}\nGET {{host}}/api/${2:endpoint}\nAuthorization: Bearer {{token}}\nHTTP 200\n[Asserts]\njsonpath \"$.success\" == true\n[Captures]\n${3:id}: jsonpath \"$.data.id\"\n", "Complete API test with auth, asserts, and captures"),
    ("example-login", "Login Flow", "# Login\nPOST {{host}}/auth/login\nContent-Type: application/json\n{\n  \"email\": \"{{email}}\",\n  \"password\": \"{{password}}\"\n}\nHTTP 200\n[Captures]\ntoken: jsonpath \"$.token\"\n\n# Protected Request\nGET {{host}}/api/profile\nAuthorization: Bearer {{token}}\nHTTP 200\n", "Login and use captured token"),
];

// ============================================================================
// hurl.config parsing (for loading variables from config)
// ============================================================================

/// Config from hurl.settings.json (JSON) or hurl.config (TOML)
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HurlConfig {
    #[serde(default)]
    variables: HurlConfigVariables,
    #[serde(default)]
    profiles: HashMap<String, ProfileConfig>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HurlConfigVariables {
    /// For JSON: explicit "inline" object. For TOML: we handle separately.
    #[serde(default)]
    inline: HashMap<String, serde_json::Value>,
    #[serde(default)]
    files: Vec<PathBuf>,
    #[serde(default)]
    secrets: HashMap<String, serde_json::Value>,
    #[serde(alias = "secrets_file", alias = "secretsFile")]
    #[serde(default)]
    secrets_file: Option<PathBuf>,
    /// Names of secrets each user provides (editor keychain or `HURL_SECRET_<name>`).
    #[serde(default, alias = "required_secrets")]
    required_secrets: Vec<String>,
}

/// Profile-specific configuration.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProfileConfig {
    #[serde(default)]
    variables: HashMap<String, serde_json::Value>,
    /// Read by the runner; parsed here so profiles with it still load.
    #[serde(default)]
    #[allow(dead_code)]
    insecure: bool,
}

// ============================================================================
// Variable Location (for go-to-definition and hover)
// ============================================================================

#[derive(Debug, Clone, PartialEq, Eq)]
enum VariableSource {
    System,                    // From system environment (lowest priority)
    EnvFile,                   // From .env, .env.local, etc.
    EnvCache,                  // From .env.cache or .env.cache.<profile> (captured variables)
    HurlConfigFile,            // From file listed in hurl.config [variables] files
    HurlConfigProfile(String), // From a profile in hurl.config that isn't selected
    SelectedProfile(String),   // From the profile the project runs with
    HurlConfig,                // From hurl.config [variables] inline
    HurlConfigSecret,          // From hurl.config [variables] secrets
    HurlOption,                // From [Options] variable: in a .hurl file
    HurlCapture,               // From [Captures] in a .hurl file (highest priority)
}

impl VariableSource {
    fn display(&self) -> String {
        match self {
            VariableSource::System => "system env".to_string(),
            VariableSource::EnvFile => ".env".to_string(),
            VariableSource::EnvCache => ".env.cache".to_string(),
            VariableSource::HurlConfigFile => "variables file".to_string(),
            VariableSource::HurlConfigProfile(name) => format!("profile: {} (not selected)", name),
            VariableSource::SelectedProfile(name) => format!("profile: {}", name),
            VariableSource::HurlConfig => "hurl.settings".to_string(),
            VariableSource::HurlConfigSecret => "secret".to_string(),
            VariableSource::HurlOption => "[Options]".to_string(),
            VariableSource::HurlCapture => "[Captures]".to_string(),
        }
    }

    /// Returns the priority (higher = takes precedence)
    fn priority(&self) -> u8 {
        match self {
            VariableSource::System => 0,
            VariableSource::EnvFile => 1,
            VariableSource::EnvCache => 2,
            VariableSource::HurlConfigFile => 3,
            VariableSource::HurlConfigProfile(_) => 4,
            VariableSource::SelectedProfile(_) => 5,
            VariableSource::HurlConfig => 5,
            VariableSource::HurlConfigSecret => 5,
            VariableSource::HurlOption => 6,
            VariableSource::HurlCapture => 7,
        }
    }
}

#[derive(Debug, Clone)]
struct VariableLocation {
    uri: Url,
    line: u32,
    column: u32,
    value: String,
    source: VariableSource,
    /// File name for display (cached to avoid repeated parsing)
    file_name: String,
    /// The workspace level the value comes from, 1 for the outermost and higher for
    /// nearer ones; 0 for values that belong to no level (system env, inactive env files).
    level: usize,
}

impl VariableLocation {
    /// Precedence, higher wins. The nearest workspace level wins over the ones above it,
    /// whatever the kind of source, as in the runner; within a level, the kind decides
    /// (settings over `.env`). Values in the `.hurl` files themselves win over all levels.
    fn rank(&self) -> (u8, usize, u8) {
        match self.source {
            // The selected profile wins over every level, as in the runner; the
            // file's own [Options] and captures still win over it.
            VariableSource::HurlOption
            | VariableSource::HurlCapture
            | VariableSource::SelectedProfile(_) => (2, 0, self.source.priority()),
            // Profiles the project doesn't run with come last: listed, never the value
            // unless nothing else sets it.
            VariableSource::HurlConfigProfile(_) => (0, 0, self.source.priority()),
            _ => (1, self.level, self.source.priority()),
        }
    }
}

/// All known sources for a variable, sorted by priority (highest first).
#[derive(Debug, Clone)]
struct VariableInfo {
    /// All sources sorted by priority descending (index 0 = effective)
    sources: Vec<VariableLocation>,
}

// ============================================================================
// Assertion Cache Data Structures (matches hurl-runner output)
// ============================================================================

/// Cached results for a single hurl file.
#[derive(Debug, Clone, Deserialize)]
struct HurlFileCache {
    /// Original file path
    #[allow(dead_code)]
    file: String,
    /// When the cache was created
    timestamp: String,
    /// Whether all entries succeeded
    #[allow(dead_code)]
    success: bool,
    /// Total execution time in ms
    #[allow(dead_code)]
    time_ms: u64,
    /// Results for each entry
    entries: Vec<EntryCacheResult>,
}

/// Cached results for a single entry (HTTP request).
#[derive(Debug, Clone, Deserialize)]
struct EntryCacheResult {
    /// Entry index (1-based)
    #[allow(dead_code)]
    index: u32,
    /// Line number where entry starts
    line: u32,
    /// Line number where entry ends (exclusive)
    #[serde(default)]
    end_line: u32,
    /// Hash of entry content for cache validation
    #[serde(default)]
    content_hash: String,
    /// HTTP method and URL
    request: String,
    /// Whether entry succeeded
    #[allow(dead_code)]
    success: bool,
    /// Response status code
    status: Option<u16>,
    /// Execution time in ms
    time_ms: u64,
    /// Assertion results
    asserts: Vec<AssertCacheResult>,
    /// Captured variables
    #[allow(dead_code)]
    captures: Vec<CaptureCacheResult>,
    /// Last response (cache format 2+)
    #[serde(default)]
    response: Option<CachedResponse>,
}

/// The last response of an entry, as hurl-runner caches it.
#[derive(Debug, Clone, Deserialize)]
struct CachedResponse {
    #[serde(default)]
    body: Option<serde_json::Value>,
    #[serde(default)]
    headers: Vec<CachedHeader>,
}

#[derive(Debug, Clone, Deserialize)]
struct CachedHeader {
    name: String,
    value: String,
}

/// Result of a single assertion from cache.
#[derive(Debug, Clone, Deserialize)]
struct AssertCacheResult {
    /// Line number of the assertion
    line: u32,
    /// Whether assertion passed
    success: bool,
    /// Error message if failed
    message: Option<String>,
}

/// Result of a capture from cache.
#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
struct CaptureCacheResult {
    name: String,
    value: String,
}

/// Compute content hash for cache validation (must match hurl-runner)
fn compute_content_hash(content: &str) -> String {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    content.hash(&mut hasher);
    format!("{:016x}", hasher.finish())
}

/// Load cache file for a hurl URI, validate content hashes, return only valid entries.
fn load_valid_cache(uri: &Url, workspace_root: &Path) -> Option<HurlFileCache> {
    let mut cache = load_cache(uri, workspace_root)?;

    let file_path = uri.to_file_path().ok()?;
    let file_content = match fs::read_to_string(&file_path) {
        Ok(content) => content,
        Err(_) => return None,
    };
    let file_lines: Vec<&str> = file_content.lines().collect();
    let total_lines = file_lines.len() as u32;

    cache.entries.retain(|entry| {
        if !entry.content_hash.is_empty() && entry.line > 0 && entry.end_line > 0 {
            let start_idx = (entry.line - 1) as usize;
            let end_idx = ((entry.end_line - 1) as usize).min(file_lines.len());
            if start_idx < file_lines.len() {
                let entry_text: String = file_lines[start_idx..end_idx].join("\n");
                let current_hash = compute_content_hash(&entry_text);
                current_hash == entry.content_hash
            } else {
                false
            }
        } else {
            entry.line <= total_lines
        }
    });

    Some(cache)
}

/// The cache of `uri` as written, including entries edited since they ran.
fn load_cache(uri: &Url, workspace_root: &Path) -> Option<HurlFileCache> {
    let file_name = uri
        .to_file_path()
        .ok()
        .and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string()))?;

    // Format 2 mirrors the source path under .hurl/cache/; format 1 used the file name only.
    let mirrored = uri.to_file_path().ok().and_then(|p| {
        let rel = p.strip_prefix(workspace_root).ok()?.to_path_buf();
        let mut name = rel.into_os_string();
        name.push(".json");
        Some(workspace_root.join(".hurl/cache").join(name))
    });
    let legacy = workspace_root
        .join(".hurl/cache")
        .join(format!("{}.json", file_name));
    let cache_content = mirrored
        .and_then(|p| fs::read_to_string(p).ok())
        .or_else(|| fs::read_to_string(&legacy).ok())?;
    serde_json::from_str(&cache_content).ok()
}

/// 1-based index of the request that contains 0-based `line` in `content`.
fn entry_index_at(content: &str, line: u32) -> Option<u32> {
    let mut index = 0;
    for (i, l) in content.lines().enumerate() {
        if i as u32 > line {
            break;
        }
        if is_http_method_line(l.trim_start()) {
            index += 1;
        }
    }
    (index > 0).then_some(index)
}

/// Format hover text for an `[Asserts]` section header.
fn format_assert_section_hover(
    entry: &EntryCacheResult,
    file_lines: &[&str],
    timestamp: &str,
) -> Option<String> {
    let passed = entry.asserts.iter().filter(|a| a.success).count();
    let failed = entry.asserts.iter().filter(|a| !a.success).count();
    let total = entry.asserts.len();

    if total == 0 {
        return None;
    }

    let mut text = String::new();

    if failed == 0 {
        text.push_str(&format!("**Asserts: {} passed** ✓\n\n", total));
    } else {
        text.push_str(&format!(
            "**Asserts: {} passed, {} failed** ✗\n\n",
            passed, failed
        ));
    }

    let status_str = entry
        .status
        .map(|s| format!("HTTP {}", s))
        .unwrap_or_default();
    text.push_str(&format!(
        "`{}` — {} — {}ms\n\n",
        entry.request, status_str, entry.time_ms
    ));

    text.push_str("---\n\n");

    for assert in &entry.asserts {
        let icon = if assert.success { "✓" } else { "✗" };
        let line_content = if assert.line > 0 {
            file_lines
                .get((assert.line - 1) as usize)
                .map(|l| l.trim())
                .unwrap_or("?")
        } else {
            "?"
        };
        if assert.success {
            text.push_str(&format!("- {} `{}`\n", icon, line_content));
        } else {
            let err = assert.message.as_deref().unwrap_or("assertion failed");
            text.push_str(&format!("- {} `{}` — {}\n", icon, line_content, err));
        }
    }

    text.push_str(&format!("\n_Last run: {}_", timestamp));

    Some(text)
}

/// Format hover text for an individual assert line.
fn format_assert_line_hover(entry: &EntryCacheResult, line_1based: u32) -> Option<String> {
    let matching: Vec<&AssertCacheResult> = entry
        .asserts
        .iter()
        .filter(|a| a.line == line_1based)
        .collect();

    if matching.is_empty() {
        return None;
    }

    let status_str = entry
        .status
        .map(|s| format!("HTTP {}", s))
        .unwrap_or_default();
    let request_summary = format!("`{}` — {} — {}ms", entry.request, status_str, entry.time_ms);

    let mut text = String::new();

    for (i, assert) in matching.iter().enumerate() {
        if i > 0 {
            text.push_str("\n\n---\n\n");
        }
        if assert.success {
            text.push_str("**Assertion passed** ✓\n\n");
            text.push_str(&format!("_{}_", request_summary));
        } else {
            text.push_str("**Assertion failed** ✗\n\n");
            if let Some(msg) = &assert.message {
                text.push_str(&format!("```\n{}\n```\n\n", msg));
            }
            text.push_str(&format!("_{}_", request_summary));
        }
    }

    Some(text)
}

impl VariableInfo {
    fn new() -> Self {
        Self {
            sources: Vec::new(),
        }
    }

    /// Adds a source and maintains priority order (highest first)
    /// Deduplicates by file path - if same file already exists, update it
    fn add_source(&mut self, loc: VariableLocation) {
        // Check for existing source from the same file and source type
        if let Some(existing) = self
            .sources
            .iter_mut()
            .find(|s| s.uri == loc.uri && s.source == loc.source)
        {
            // Update existing source with new value
            existing.value = loc.value;
            existing.line = loc.line;
            return;
        }

        // Insert maintaining descending priority order. Among sources of the same kind
        // the one added last wins: levels load from the workspace down, so the nearest
        // level wins, as in the runner (and `.env.local` over `.env`).
        let rank = loc.rank();
        let pos = self
            .sources
            .iter()
            .position(|s| s.rank() <= rank)
            .unwrap_or(self.sources.len());
        self.sources.insert(pos, loc);
    }

    /// Returns the effective (highest priority) location
    fn effective(&self) -> Option<&VariableLocation> {
        self.sources.first()
    }

    /// Returns all sources for precedence display
    fn all_sources(&self) -> &[VariableLocation] {
        &self.sources
    }
}

/// The key a project root is stored under: its path as text, with Windows drive letters
/// and separators in one form, so the client's path and the server's match.
fn root_key(root: &Path) -> String {
    let s = root.to_string_lossy().to_string();
    if cfg!(windows) {
        s.replace('/', "\\").to_lowercase()
    } else {
        s
    }
}

/// Files whose content defines variables: `.env` files, `settings.json` and `.hurl` files
/// (captures, `[Options]`).
fn defines_variables(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.ends_with(".hurl")
        || name == ".env"
        || name.starts_with(".env.")
        || (name == "settings.json" && path.contains("/.hurl/"))
}

/// Parameters of the `hurl/variables` request.
#[derive(Debug, Deserialize)]
pub struct VariablesParams {
    /// The project root (the folder holding `.hurl/`).
    pub root: String,
}

/// Parameters of the `hurl/activeProfile` notification.
#[derive(Debug, Deserialize)]
pub struct ActiveProfileParams {
    /// The project root (the folder holding `.hurl/`).
    pub root: String,
    /// The selected profile; null or absent for none.
    #[serde(default)]
    pub profile: Option<String>,
}

/// One `.env` line as `(name, value)`, read the way runs read it (`hurl_runner::dotenv`):
/// `export ` dropped, spaces around `=` dropped, one pair of matching quotes removed.
/// None for blank lines, comments and lines without a name. A lone quote stays as it is
/// (`KEY="` is half-typed, and runs report it), it is never a slice of nothing.
fn dotenv_pair(line: &str) -> Option<(&str, &str)> {
    let trimmed = line.trim();
    if trimmed.is_empty() || trimmed.starts_with('#') {
        return None;
    }
    let body = trimmed.strip_prefix("export ").unwrap_or(trimmed);
    let (name, value) = body.split_once('=')?;
    let name = name.trim();
    if name.is_empty() {
        return None;
    }
    let value = value.trim();
    let unquoted = [('"', '"'), ('\'', '\'')]
        .iter()
        .find_map(|&(open, close)| value.strip_prefix(open).and_then(|v| v.strip_suffix(close)));
    Some((name, unquoted.unwrap_or(value)))
}

/// Characters a variable's value can't carry inside a URL's query string as-is.
/// Folding: each request (with its response), each section (`[Asserts]`, …) and each
/// response, for editors without their own (Neovim's `vim.lsp.foldexpr`).
fn folding_ranges(content: &str) -> Vec<FoldingRange> {
    let lines: Vec<&str> = content.lines().collect();
    // Requests: from their method line to the line before the next request's comments.
    let starts: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| is_http_method_line(l.trim_start()))
        .map(|(i, _)| i)
        .collect();
    let last_content = |from: usize, to: usize| -> usize {
        // The last line before `to` that isn't blank or a comment, not before `from`.
        let mut e = to;
        while e > from {
            let t = lines[e - 1].trim();
            if t.is_empty() || t.starts_with('#') {
                e -= 1;
            } else {
                break;
            }
        }
        e.saturating_sub(1).max(from)
    };
    let fold = |start: usize, end: usize| FoldingRange {
        start_line: start as u32,
        end_line: end as u32,
        kind: Some(FoldingRangeKind::Region),
        ..Default::default()
    };
    let mut out = Vec::new();
    for (k, &start) in starts.iter().enumerate() {
        let limit = starts.get(k + 1).copied().unwrap_or(lines.len());
        let end = last_content(start, limit);
        if end > start {
            out.push(fold(start, end));
        }
        // Sections and the response inside the request.
        let mut marks: Vec<usize> = (start + 1..=end)
            .filter(|&i| {
                let t = lines[i].trim();
                (t.starts_with('[') && t.ends_with(']') && t.len() > 2)
                    || t.starts_with("HTTP ")
                    || t.starts_with("HTTP/")
            })
            .collect();
        marks.push(end + 1);
        for w in marks.windows(2) {
            let (s, e) = (w[0], last_content(w[0], w[1]));
            if e > s {
                out.push(fold(s, e));
            }
        }
        if let Some(&response) = marks
            .iter()
            .find(|&&i| i <= end && lines[i].trim_start().starts_with("HTTP"))
        {
            if end > response {
                out.push(fold(response, end));
            }
        }
    }
    out
}

/// Names that `[Captures]` sections of `content` define.
fn captured_names(content: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_captures = false;
    for l in content.lines() {
        let t = l.trim();
        if t.starts_with('[') && t.ends_with(']') {
            in_captures = t == "[Captures]";
        } else if is_http_method_line(t) || t.starts_with("HTTP") {
            in_captures = false;
        } else if in_captures {
            if let Some((name, _)) = t.split_once(':') {
                let name = name.trim();
                if !name.is_empty() && !name.starts_with('#') {
                    out.push(name.to_string());
                }
            }
        }
    }
    out
}

/// Edit distance, for "did you mean" fixes.
fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut cur = vec![i; b.len() + 1];
        for j in 1..=b.len() {
            let cost = usize::from(!a[i - 1].eq_ignore_ascii_case(&b[j - 1]));
            cur[j] = (prev[j] + 1).min(cur[j - 1] + 1).min(prev[j - 1] + cost);
        }
        prev = cur;
    }
    prev[b.len()]
}

static UNDEFINED_VAR: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^Variable `([^`]+)` is used but not defined").unwrap());
static OLDER_NAME: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^`(\w+)` is an older name of the `(\w+)`").unwrap());

/// Quick fixes for the server's own diagnostics: a misspelled variable ("Change to
/// {{host}}") and an older filter or predicate name.
fn quick_fixes(
    uri: &Url,
    lines: &[&str],
    diagnostics: &[Diagnostic],
    known: &[String],
) -> Vec<CodeActionOrCommand> {
    let mut out = Vec::new();
    let edit = |range: Range, text: String| WorkspaceEdit {
        changes: Some(HashMap::from([(
            uri.clone(),
            vec![TextEdit {
                range,
                new_text: text,
            }],
        )])),
        ..Default::default()
    };
    for d in diagnostics {
        if let Some(c) = UNDEFINED_VAR.captures(&d.message) {
            let name = &c[1];
            let mut close: Vec<(usize, &String)> = known
                .iter()
                .filter(|k| k.as_str() != name)
                .map(|k| (edit_distance(name, k), k))
                .filter(|(dist, k)| *dist <= 2.max(k.len() / 4))
                .collect();
            close.sort();
            close.dedup_by(|a, b| a.1 == b.1);
            let line = lines
                .get(d.range.start.line as usize)
                .copied()
                .unwrap_or("");
            // The name inside the diagnostic's range (it may cover `{{name}}`).
            let from = d.range.start.character as usize;
            let Some(at) = line
                .char_indices()
                .map(|(i, _)| i)
                .skip_while(|&i| line[..i].chars().count() < from)
                .find(|&i| line[i..].starts_with(name))
            else {
                continue;
            };
            let col = line[..at].chars().count() as u32;
            let range = Range {
                start: Position {
                    line: d.range.start.line,
                    character: col,
                },
                end: Position {
                    line: d.range.start.line,
                    character: col + name.chars().count() as u32,
                },
            };
            for (i, (_, to)) in close.into_iter().take(3).enumerate() {
                out.push(CodeActionOrCommand::CodeAction(CodeAction {
                    title: format!("Change to {{{{{to}}}}}"),
                    kind: Some(CodeActionKind::QUICKFIX),
                    diagnostics: Some(vec![d.clone()]),
                    edit: Some(edit(range, to.clone())),
                    is_preferred: Some(i == 0),
                    ..Default::default()
                }));
            }
        } else if let Some(c) = OLDER_NAME.captures(&d.message) {
            let to = c[2].to_string();
            out.push(CodeActionOrCommand::CodeAction(CodeAction {
                title: format!("Change to {to}"),
                kind: Some(CodeActionKind::QUICKFIX),
                diagnostics: Some(vec![d.clone()]),
                edit: Some(edit(d.range, to)),
                is_preferred: Some(true),
                ..Default::default()
            }));
        }
    }
    out
}

/// Whether the comment lines right above the request line `request_line` (0-based) bind a
/// `# @<phase>` hook.
fn hook_comment_above(lines: &[&str], request_line: usize, phase: &str) -> bool {
    lines[..request_line.min(lines.len())]
        .iter()
        .rev()
        .take_while(|l| l.trim_start().starts_with('#'))
        .filter_map(|l| script_hooks::parse_directive(l))
        .any(|d| d.phase == phase)
}

fn needs_query_encoding(value: &str) -> bool {
    value
        .chars()
        .any(|c| !c.is_ascii() || c.is_ascii_whitespace() || "'\"#&+%<>`{}|\\^[]".contains(c))
}

/// Warns about `{{var}}` in a request line's inline query string when the variable's known
/// value needs encoding: Hurl inserts it as-is and curl rejects the URL ("Malformed input").
/// `[Query]` encodes values, so the client offers "Move query parameters to [Query]".
fn inline_query_diagnostics(
    lines: &[&str],
    workspace_vars: &HashMap<String, VariableInfo>,
) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for (line_num, line) in lines.iter().enumerate() {
        let trimmed = line.trim_start();
        if !is_http_method_line(trimmed) {
            continue;
        }
        let Some(q) = line.find('?') else { continue };
        for cap in VAR_REGEX.captures_iter(&line[q..]) {
            let name = &cap[1];
            let Some(value) = workspace_vars
                .get(name)
                .and_then(|v| v.effective())
                .map(|l| l.value.as_str())
            else {
                continue;
            };
            // A capture's value is known only at run time.
            if value == "<captured>" || !needs_query_encoding(value) {
                continue;
            }
            let m = cap.get(0).expect("whole match");
            out.push(Diagnostic {
                range: Range {
                    start: Position {
                        line: line_num as u32,
                        character: (q + m.start()) as u32,
                    },
                    end: Position {
                        line: line_num as u32,
                        character: (q + m.end()) as u32,
                    },
                },
                severity: Some(DiagnosticSeverity::WARNING),
                source: Some("hurl-lsp".to_string()),
                code: Some(NumberOrString::String("L006".to_string())),
                message: format!(
                    "`{{{{{name}}}}}` is {value:?}, which a URL can't carry as-is: the request \
                     will fail with \"URL rejected: Malformed input\". Move the query \
                     parameters to [Query], which encodes them."
                ),
                ..Default::default()
            });
        }
    }
    out
}

// ============================================================================
// JSON Schema Validation
// ============================================================================

/// Schema mapping configuration for request/response bodies
#[derive(Debug, Clone, Deserialize)]
struct SchemaMapping {
    /// URL pattern (glob or regex) to match against request URLs
    url_pattern: String,
    /// Content-Type to match (e.g., "application/json")
    #[serde(default)]
    content_type: Option<String>,
    /// HTTP method to match (e.g., "POST", "PUT"). None matches any method.
    #[serde(default)]
    http_method: Option<String>,
    /// Path to schema file relative to .hurl/schemas/
    schema: String,
}

/// Schema mappings file structure (.hurl/schemas/mappings.json)
#[derive(Debug, Clone, Deserialize)]
struct SchemaMappingsFile {
    #[serde(default)]
    request: Vec<SchemaMapping>,
    #[serde(default)]
    response: Vec<SchemaMapping>,
}

/// Loaded schema with compiled validator and raw schema for snippet generation
struct LoadedSchema {
    /// The compiled JSON schema validator
    validator: jsonschema::Validator,
    /// Raw schema JSON for snippet generation
    schema_json: serde_json::Value,
    /// Source file path for error messages
    path: PathBuf,
}

impl std::fmt::Debug for LoadedSchema {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoadedSchema")
            .field("path", &self.path)
            .finish()
    }
}

impl LoadedSchema {
    /// Generate a JSON snippet from the schema with VSCode snippet placeholders
    fn generate_snippet(
        &self,
        type_defaults: Option<&serde_json::Map<String, serde_json::Value>>,
    ) -> String {
        let mut placeholder_idx = 1;

        self.schema_to_snippet(&self.schema_json, &mut placeholder_idx, 0, type_defaults)
    }

    /// Convert schema to JSON snippet with placeholders
    fn schema_to_snippet(
        &self,
        schema: &serde_json::Value,
        idx: &mut u32,
        indent: usize,
        type_defaults: Option<&serde_json::Map<String, serde_json::Value>>,
    ) -> String {
        let indent_str = "  ".repeat(indent);
        let inner_indent = "  ".repeat(indent + 1);

        // Check for default/example first
        if let Some(default) = schema.get("default") {
            return self.value_to_snippet(default, idx, indent);
        }
        if let Some(example) = schema.get("example") {
            return self.value_to_snippet(example, idx, indent);
        }

        // An enum: a choice of its values (one value: that value).
        if let Some(enum_values) = schema.get("enum").and_then(|v| v.as_array()) {
            let i = *idx;
            if let Some(choice) = enum_choice(i, enum_values) {
                *idx += 1;
                return choice;
            }
            if let Some(first) = enum_values.first() {
                return self.value_to_snippet(first, idx, indent);
            }
        }

        // Check for const
        if let Some(const_val) = schema.get("const") {
            return self.value_to_snippet(const_val, idx, indent);
        }

        // Handle by type
        let schema_type = schema.get("type").and_then(|v| v.as_str());

        match schema_type {
            Some("object") => {
                let properties = schema.get("properties").and_then(|v| v.as_object());
                let required = schema
                    .get("required")
                    .and_then(|v| v.as_array())
                    .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect::<Vec<_>>())
                    .unwrap_or_default();

                if let Some(props) = properties {
                    // Sort: required fields first, then alphabetical
                    let mut prop_names: Vec<&String> = props.keys().collect();
                    prop_names.sort_by(|a, b| {
                        let a_req = required.contains(&a.as_str());
                        let b_req = required.contains(&b.as_str());
                        match (a_req, b_req) {
                            (true, false) => std::cmp::Ordering::Less,
                            (false, true) => std::cmp::Ordering::Greater,
                            _ => a.cmp(b),
                        }
                    });

                    let mut parts = Vec::new();
                    for name in prop_names {
                        if let Some(prop_schema) = props.get(name) {
                            let value =
                                self.schema_to_snippet(prop_schema, idx, indent + 1, type_defaults);
                            parts.push(format!("{}\"{}\": {}", inner_indent, name, value));
                        }
                    }

                    if parts.is_empty() {
                        format!("{{${}}}", {
                            let i = *idx;
                            *idx += 1;
                            i
                        })
                    } else {
                        format!("{{\n{}\n{}}}", parts.join(",\n"), indent_str)
                    }
                } else {
                    format!("{{${}}}", {
                        let i = *idx;
                        *idx += 1;
                        i
                    })
                }
            }

            Some("array") => {
                let items = schema.get("items");
                if let Some(item_schema) = items {
                    let item = self.schema_to_snippet(item_schema, idx, indent + 1, type_defaults);
                    format!("[\n{}{}\n{}]", inner_indent, item, indent_str)
                } else {
                    format!("[${}]", {
                        let i = *idx;
                        *idx += 1;
                        i
                    })
                }
            }

            Some("string") => {
                let format = schema.get("format").and_then(|v| v.as_str());
                let default_str = lookup_type_default(type_defaults, "string", format)
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let i = *idx;
                *idx += 1;
                format!("\"${{{}:{}}}\"", i, default_str)
            }

            Some("number") | Some("integer") => {
                let type_name = schema_type.unwrap_or("number");
                let format = schema.get("format").and_then(|v| v.as_str());
                let default_num = lookup_type_default(type_defaults, type_name, format)
                    .and_then(|v| v.as_i64())
                    .or_else(|| schema.get("minimum").and_then(|v| v.as_i64()))
                    .unwrap_or(0);
                let i = *idx;
                *idx += 1;
                format!("${{{}:{}}}", i, default_num)
            }

            Some("boolean") => {
                let format = schema.get("format").and_then(|v| v.as_str());
                let default_bool = lookup_type_default(type_defaults, "boolean", format)
                    .and_then(|v| v.as_bool())
                    .unwrap_or(true);
                let i = *idx;
                *idx += 1;
                format!("${{{}:{}}}", i, default_bool)
            }

            Some("null") => "null".to_string(),

            _ => {
                // Unknown type - provide empty placeholder
                let i = *idx;
                *idx += 1;
                format!("${}", i)
            }
        }
    }

    /// Convert a concrete JSON value to snippet format
    fn value_to_snippet(&self, value: &serde_json::Value, idx: &mut u32, indent: usize) -> String {
        match value {
            serde_json::Value::String(s) => {
                let i = *idx;
                *idx += 1;
                format!("\"${{{}:{}}}\"", i, s.replace('"', "\\\""))
            }
            serde_json::Value::Number(n) => {
                let i = *idx;
                *idx += 1;
                format!("${{{}:{}}}", i, n)
            }
            serde_json::Value::Bool(b) => {
                let i = *idx;
                *idx += 1;
                format!("${{{}:{}}}", i, b)
            }
            serde_json::Value::Null => "null".to_string(),
            serde_json::Value::Array(arr) => {
                if arr.is_empty() {
                    format!("[${}]", {
                        let i = *idx;
                        *idx += 1;
                        i
                    })
                } else {
                    let inner_indent = "  ".repeat(indent + 1);
                    let indent_str = "  ".repeat(indent);
                    let items: Vec<String> = arr
                        .iter()
                        .map(|v| {
                            format!(
                                "{}{}",
                                inner_indent,
                                self.value_to_snippet(v, idx, indent + 1)
                            )
                        })
                        .collect();
                    format!("[\n{}\n{}]", items.join(",\n"), indent_str)
                }
            }
            serde_json::Value::Object(obj) => {
                if obj.is_empty() {
                    format!("{{${}}}", {
                        let i = *idx;
                        *idx += 1;
                        i
                    })
                } else {
                    let inner_indent = "  ".repeat(indent + 1);
                    let indent_str = "  ".repeat(indent);
                    let items: Vec<String> = obj
                        .iter()
                        .map(|(k, v)| {
                            format!(
                                "{}\"{}\": {}",
                                inner_indent,
                                k,
                                self.value_to_snippet(v, idx, indent + 1)
                            )
                        })
                        .collect();
                    format!("{{\n{}\n{}}}", items.join(",\n"), indent_str)
                }
            }
        }
    }

    /// Generate plain JSON (no snippets) for preview
    fn generate_example_json(
        &self,
        type_defaults: Option<&serde_json::Map<String, serde_json::Value>>,
    ) -> String {
        let json = self.schema_to_example(&self.schema_json, type_defaults);
        serde_json::to_string_pretty(&json).unwrap_or_else(|_| "{}".to_string())
    }

    /// Convert schema to example JSON value
    fn schema_to_example(
        &self,
        schema: &serde_json::Value,
        type_defaults: Option<&serde_json::Map<String, serde_json::Value>>,
    ) -> serde_json::Value {
        // Check for default/example first
        if let Some(default) = schema.get("default") {
            return default.clone();
        }
        if let Some(example) = schema.get("example") {
            return example.clone();
        }

        // Check for enum
        if let Some(enum_values) = schema.get("enum").and_then(|v| v.as_array()) {
            if let Some(first) = enum_values.first() {
                return first.clone();
            }
        }

        let schema_type = schema.get("type").and_then(|v| v.as_str());

        match schema_type {
            Some("object") => {
                let mut obj = serde_json::Map::new();
                if let Some(props) = schema.get("properties").and_then(|v| v.as_object()) {
                    for (name, prop_schema) in props {
                        obj.insert(
                            name.clone(),
                            self.schema_to_example(prop_schema, type_defaults),
                        );
                    }
                }
                serde_json::Value::Object(obj)
            }
            Some("array") => {
                if let Some(items) = schema.get("items") {
                    serde_json::Value::Array(vec![self.schema_to_example(items, type_defaults)])
                } else {
                    serde_json::Value::Array(vec![])
                }
            }
            Some("string") => {
                let format = schema.get("format").and_then(|v| v.as_str());
                if let Some(val) = lookup_type_default(type_defaults, "string", format) {
                    return val.clone();
                }
                serde_json::Value::String(String::new())
            }
            Some("number") => {
                let format = schema.get("format").and_then(|v| v.as_str());
                if let Some(val) = lookup_type_default(type_defaults, "number", format) {
                    return val.clone();
                }
                serde_json::json!(0)
            }
            Some("integer") => {
                let format = schema.get("format").and_then(|v| v.as_str());
                if let Some(val) = lookup_type_default(type_defaults, "integer", format) {
                    return val.clone();
                }
                serde_json::json!(0)
            }
            Some("boolean") => {
                let format = schema.get("format").and_then(|v| v.as_str());
                if let Some(val) = lookup_type_default(type_defaults, "boolean", format) {
                    return val.clone();
                }
                serde_json::json!(true)
            }
            Some("null") => serde_json::Value::Null,
            _ => serde_json::Value::Null,
        }
    }
}

/// Schema cache indexed by workspace root
#[derive(Debug, Default)]
struct SchemaCache {
    /// Request body schemas: (url_pattern, content_type) -> schema
    request_schemas: Vec<(SchemaMapping, LoadedSchema)>,
    /// Response body schemas: (url_pattern, content_type) -> schema
    response_schemas: Vec<(SchemaMapping, LoadedSchema)>,
    /// User-configurable type/format defaults from defaults.schema.json
    type_defaults: Option<serde_json::Map<String, serde_json::Value>>,
}

// ============================================================================
// Pure Functions (extracted for testability)
// ============================================================================

/// The `.hurl/` levels above project `root` whose variables it inherits, the workspace
/// first: up to the repository root (`.git`), the home folder, or a level whose settings
/// say `"inherit": false`. Empty when `root` itself says `"inherit": false`.
/// `loc`'s display name with the level folder in front (`orders/.hurl/.env`), so hovers
/// tell apart the same file name at different levels.
fn level_label(loc: &VariableLocation, level: &Path) -> String {
    let Ok(path) = loc.uri.to_file_path() else {
        return loc.file_name.clone();
    };
    let base = level.parent().unwrap_or(level);
    let (Ok(rel), Some(name)) = (path.strip_prefix(base), path.file_name()) else {
        return loc.file_name.clone();
    };
    let rel = rel.display().to_string().replace('\\', "/");
    loc.file_name.replacen(&*name.to_string_lossy(), &rel, 1)
}

/// An env file that a run does not read unless `HURL_ENV` names it: `.env.staging`,
/// `.env.example`. Its values are still known (for completion), but they rank last.
fn is_inactive_env_file(file_name: &str, hurl_env: Option<&str>) -> bool {
    let Some(suffix) = file_name.strip_prefix(".env.") else {
        return false;
    };
    suffix != "local" && !is_capture_file(file_name) && Some(suffix) != hurl_env
}

/// A file with captured values, of any profile: `.env.cache`, `.env.cache.dev`.
fn is_capture_file(file_name: &str) -> bool {
    file_name
        .strip_prefix(".env.cache")
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

fn inherited_levels(root: &Path) -> Vec<PathBuf> {
    let standalone = |dir: &Path| {
        fs::read_to_string(dir.join(".hurl/settings.json"))
            .ok()
            .and_then(|s| jsonc::parse(&s).ok())
            .is_some_and(|v| v.get("inherit") == Some(&serde_json::Value::Bool(false)))
    };
    let home = std::env::var_os("HOME")
        .or_else(|| std::env::var_os("USERPROFILE"))
        .map(PathBuf::from);
    let mut out = Vec::new();
    if standalone(root) || root.join(".git").exists() {
        return out;
    }
    for dir in root.ancestors().skip(1) {
        if home.as_deref() == Some(dir) {
            break;
        }
        if dir.join(".hurl").is_dir() {
            out.push(dir.to_path_buf());
            if standalone(dir) {
                break;
            }
        }
        if dir.join(".git").exists() {
            break;
        }
    }
    out.reverse();
    out
}

/// Check if a line starts with an HTTP method.
/// Uses first-byte fast path to avoid unnecessary comparisons.
#[inline]
fn is_http_method_line(trimmed: &str) -> bool {
    match trimmed.as_bytes().first() {
        Some(b'G' | b'P' | b'D' | b'H' | b'O' | b'C' | b'T') => HTTP_METHODS
            .iter()
            .any(|m| trimmed.starts_with(m) && (trimmed.get(m.len()..m.len() + 1) == Some(" "))),
        _ => false,
    }
}

/// Simple glob-style pattern matching for URLs
/// One symbol per request: its range runs from the method line to the last non-blank line
/// before the next request, and its selection range is the method line. The selection is
/// always inside the range, as VS Code requires.
fn document_symbols(content: &str) -> Vec<DocumentSymbol> {
    let lines: Vec<&str> = content.lines().collect();
    let width = |l: usize| lines.get(l).map_or(0, |s| s.encode_utf16().count() as u32);
    let starts: Vec<usize> = lines
        .iter()
        .enumerate()
        .filter(|(_, l)| {
            let t = l.trim_start();
            is_http_method_line(t)
                && HTTP_METHODS.iter().any(|m| {
                    t.strip_prefix(m)
                        .is_some_and(|rest| rest.starts_with([' ', '\t']))
                })
        })
        .map(|(i, _)| i)
        .collect();
    starts
        .iter()
        .enumerate()
        .map(|(k, &start)| {
            let next = starts.get(k + 1).copied().unwrap_or(lines.len());
            let mut end = next.saturating_sub(1).max(start);
            while end > start && lines[end].trim().is_empty() {
                end -= 1;
            }
            let trimmed = lines[start].trim();
            let method = trimmed.split_whitespace().next().unwrap_or("").to_string();
            #[allow(deprecated)]
            DocumentSymbol {
                name: trimmed.to_string(),
                detail: Some(method),
                kind: SymbolKind::FUNCTION,
                tags: None,
                deprecated: None,
                range: Range {
                    start: Position::new(start as u32, 0),
                    end: Position::new(end as u32, width(end)),
                },
                selection_range: Range {
                    start: Position::new(start as u32, 0),
                    end: Position::new(start as u32, width(start)),
                },
                children: None,
            }
        })
        .collect()
}

/// Makes accepting a `{{variable}}` completion write exactly one `{{name}}`: the edit
/// replaces what was typed from the `{{` (or the partial name) up to the cursor, plus a
/// closing `}}` the editor auto-inserted after it. Without this, accepting `{{host}}`
/// after typing `{{ho` gave `{{{{host}}`, and after an auto-closed `{{}}` gave
/// `{{host}}}}`.
/// End of the edit for the whole-body JSON snippet: the cursor, or the end of
/// the line when all that follows the cursor is the `}` the editor auto-closed.
fn json_body_start_end(line: &str, position: Position) -> Position {
    let units: Vec<u16> = line.encode_utf16().collect();
    let cursor = (position.character as usize).min(units.len());
    let after = String::from_utf16_lossy(&units[cursor..]);
    if after.trim() == "}" {
        Position {
            line: position.line,
            character: units.len() as u32,
        }
    } else {
        position
    }
}

/// Makes accepting an item replace what was typed for it, as the editor would
/// otherwise replace only its own idea of a word (which stops at `-`, `/`, `[`
/// and `"`): `Content-Ty` becomes `Content-Type: `, not `Content-Content-Type: `.
/// Also takes in the `]` or `"` the editor auto-closed right after the edit.
/// Files a `file,` body or multipart part can use, relative to `root`: any file
/// three levels deep at most, nearest first, leaving out hidden folders, build
/// output and .hurl files.
fn body_file_candidates(root: &Path) -> Vec<String> {
    const SKIP: &[&str] = &["node_modules", "target", "dist", "build", "out"];
    let mut found: Vec<(usize, String)> = Vec::new();
    let mut dirs = vec![(root.to_path_buf(), 0usize)];
    while let Some((dir, depth)) = dirs.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if depth < 2 && !SKIP.contains(&name.as_str()) {
                    dirs.push((path, depth + 1));
                }
            } else if !name.ends_with(".hurl") {
                if let Ok(rel) = path.strip_prefix(root) {
                    let rel = rel.to_string_lossy().replace('\\', "/");
                    found.push((depth, rel));
                }
            }
        }
    }
    found.sort();
    found.into_iter().take(100).map(|(_, p)| p).collect()
}

fn fix_typed_prefixes(line: &str, position: Position, items: &mut [CompletionItem]) {
    let units: Vec<u16> = line.encode_utf16().collect();
    let cursor = (position.character as usize).min(units.len());
    let before = String::from_utf16_lossy(&units[..cursor]);
    for item in items.iter_mut() {
        let (range, new_text) = match &item.text_edit {
            Some(CompletionTextEdit::Edit(e))
                if e.range.start.line == position.line && e.range.end.line == position.line =>
            {
                (e.range, e.new_text.clone())
            }
            Some(_) => continue,
            None => (
                Range::new(position, position),
                item.insert_text
                    .clone()
                    .unwrap_or_else(|| item.label.clone()),
            ),
        };
        if new_text.contains('\n') {
            // Multi-line snippets set their own ranges.
            if item.text_edit.is_none() {
                continue;
            }
        }
        let lower = new_text.to_lowercase();
        // The longest text before the cursor that the item starts with.
        let typed = before
            .char_indices()
            .map(|(i, _)| &before[i..])
            .find(|t| {
                !t.trim_start().is_empty()
                    && t == &t.trim_start()
                    && lower.starts_with(&t.to_lowercase())
            })
            .unwrap_or("");
        let typed_start = (cursor - typed.encode_utf16().count()) as u32;
        let mut start = range.start.character.min(position.character);
        let had_edit = item.text_edit.is_some();
        // Without an edit, the editor already replaces a plain word.
        let past_word = typed.chars().any(|c| !(c.is_alphanumeric() || c == '_'));
        if typed_start < start && (had_edit || past_word) {
            start = typed_start;
        } else if !had_edit {
            // The editor's own word range is right for this one.
            continue;
        }
        let end = range.end.character as usize;
        let mut end_col = range.end.character;
        if let Some(close) = new_text
            .chars()
            .last()
            .filter(|c| matches!(c, ']' | '"' | ')'))
        {
            let next = units.get(end).and_then(|u| char::from_u32(*u as u32));
            if next == Some(close) && end >= cursor {
                end_col += 1;
            }
        }
        if start == range.start.character && end_col == range.end.character && had_edit {
            continue;
        }
        if item.filter_text.is_none() {
            item.filter_text = Some(new_text.clone());
        }
        item.text_edit = Some(CompletionTextEdit::Edit(TextEdit {
            range: Range::new(
                Position::new(position.line, start),
                Position::new(position.line, end_col),
            ),
            new_text,
        }));
    }
}

fn fix_variable_edits(line: &str, position: Position, items: &mut [CompletionItem]) {
    let units: Vec<u16> = line.encode_utf16().collect();
    let cursor = (position.character as usize).min(units.len());
    let text = |a: usize, b: usize| String::from_utf16_lossy(&units[a..b]);
    let before = text(0, cursor);
    let after = text(cursor, units.len());
    let is_ident = |c: char| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.';
    let open = before
        .rfind("{{")
        .filter(|&i| !before[i..].contains("}}"))
        .map(|i| before[..i].encode_utf16().count());
    let start = open.unwrap_or_else(|| {
        let word = before
            .chars()
            .rev()
            .take_while(|c| is_ident(*c))
            .collect::<String>();
        cursor - word.encode_utf16().count()
    });
    let rest_ident: String = after.chars().take_while(|c| is_ident(*c)).collect();
    let end = if open.is_some() && after[rest_ident.len()..].starts_with("}}") {
        cursor + rest_ident.encode_utf16().count() + 2
    } else {
        cursor
    };
    let range = Range::new(
        Position::new(position.line, start as u32),
        Position::new(position.line, end as u32),
    );
    for item in items.iter_mut() {
        if !matches!(
            item.kind,
            Some(CompletionItemKind::VARIABLE) | Some(CompletionItemKind::FUNCTION)
        ) {
            continue;
        }
        let new_text = match &item.text_edit {
            Some(CompletionTextEdit::Edit(e)) => e.new_text.clone(),
            Some(CompletionTextEdit::InsertAndReplace(e)) => e.new_text.clone(),
            None => item
                .insert_text
                .clone()
                .unwrap_or_else(|| item.label.clone()),
        };
        if !(new_text.starts_with("{{") && new_text.ends_with("}}")) {
            continue;
        }
        item.text_edit = Some(CompletionTextEdit::Edit(TextEdit {
            range,
            new_text: new_text.clone(),
        }));
        item.insert_text = None;
        // One that a plain word must not match keeps its own filter.
        if open.is_some() || item.filter_text.as_deref() != Some(ONLY_BRACES) {
            item.filter_text = Some(new_text);
        }
    }
}

/// Filter text of a variable that only `{{`, not a plain word, may complete to.
const ONLY_BRACES: &str = "{{";

fn url_matches_pattern(url: &str, pattern: &str) -> bool {
    // Extract path from URL for matching
    let path = url.split('?').next().unwrap_or(url);
    let path = path
        .trim_start_matches("http://")
        .trim_start_matches("https://");
    let path = path.split('/').skip(1).collect::<Vec<_>>().join("/");

    // Simple pattern matching: ** matches anything, * matches single segment
    let pattern_parts: Vec<&str> = pattern.split('/').collect();
    let path_parts: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();

    match_pattern_parts(&pattern_parts, &path_parts)
}

fn match_pattern_parts(pattern: &[&str], path: &[&str]) -> bool {
    if pattern.is_empty() {
        return path.is_empty();
    }

    let p = pattern[0];
    if p == "**" {
        // ** matches zero or more segments
        for i in 0..=path.len() {
            if match_pattern_parts(&pattern[1..], &path[i..]) {
                return true;
            }
        }
        false
    } else if path.is_empty() {
        false
    } else if p == "*" || p == path[0] {
        match_pattern_parts(&pattern[1..], &path[1..])
    } else {
        false
    }
}

/// Validate XML syntax (well-formedness)
/// Warnings for `{{...}}` in an XML body, which Hurl sends unfilled. `first_line` is the
/// body's 0-based line; each line of the body is looked up in `lines` for the column.
fn xml_template_hints(xml: &str, first_line: usize, lines: &[&str]) -> Vec<Diagnostic> {
    let mut out = Vec::new();
    for (i, body_line) in xml.lines().enumerate() {
        if !body_line.contains("{{") {
            continue;
        }
        let line = first_line + i;
        let text = lines.get(line).copied().unwrap_or(body_line);
        let Some(start) = text.find("{{") else {
            continue;
        };
        let end = text[start..]
            .find("}}")
            .map_or(text.len(), |e| start + e + 2);
        let col = |b: usize| text[..b].encode_utf16().count() as u32;
        out.push(Diagnostic {
            range: Range {
                start: Position {
                    line: line as u32,
                    character: col(start),
                },
                end: Position {
                    line: line as u32,
                    character: col(end),
                },
            },
            severity: Some(DiagnosticSeverity::WARNING),
            source: Some("hurl-xml".to_string()),
            code: Some(NumberOrString::String("X002".to_string())),
            message: "Hurl sends an XML body as written, so {{variables}} here are not filled \
                      in. Put the XML in a ```xml multiline string to use variables."
                .to_string(),
            ..Default::default()
        });
    }
    out
}

/// A snippet choice of an enum's values (None with fewer than two). When every value is a
/// string the quotes go outside the choice, so typing over it still gives a JSON string.
fn enum_choice(idx: u32, values: &[serde_json::Value]) -> Option<String> {
    let esc = |t: &str| {
        t.replace('\\', "\\\\")
            .replace(',', "\\,")
            .replace('|', "\\|")
            .replace('$', "\\$")
    };
    let values: Vec<&serde_json::Value> = values
        .iter()
        .filter(|v| !v.is_object() && !v.is_array())
        .collect();
    if values.len() < 2 {
        return None;
    }
    if values.iter().all(|v| v.is_string()) {
        let inner: Vec<String> = values
            .iter()
            .map(|v| {
                let json = v.to_string();
                esc(&json[1..json.len() - 1])
            })
            .collect();
        return Some(format!("\"${{{}|{}|}}\"", idx, inner.join(",")));
    }
    let all: Vec<String> = values.iter().map(|v| esc(&v.to_string())).collect();
    Some(format!("${{{}|{}|}}", idx, all.join(",")))
}

fn validate_xml_syntax(xml: &str) -> std::result::Result<(), String> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().trim_text(true);

    let mut buf = Vec::new();
    loop {
        match reader.read_event_into(&mut buf) {
            Ok(Event::Eof) => break,
            Err(e) => return Err(format!("at position {}: {}", reader.error_position(), e)),
            _ => {}
        }
        buf.clear();
    }
    Ok(())
}

/// Determine where we are in the document structure
/// Check if body has already started in the current request (between method line and HTTP response)
/// Returns (body_started, body_type) where body_type indicates what kind of body
fn has_body_started(lines: &[&str], from_line: usize) -> (bool, Option<&'static str>) {
    // Scan backwards from current line to find request line
    // Track if we've seen body content
    for i in (0..from_line).rev() {
        let line = lines.get(i).copied().unwrap_or("");
        let trimmed = line.trim();

        // Skip empty lines and comments
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }

        // Stop at HTTP response - we're past the request
        if trimmed.starts_with("HTTP") {
            return (false, None);
        }

        // Stop at request line - no body before this
        if HTTP_METHODS.iter().any(|m| trimmed.starts_with(m)) {
            return (false, None);
        }

        // Check for body starts
        if trimmed.starts_with('{') && !trimmed.starts_with("{{") {
            return (true, Some("json"));
        }
        if trimmed.starts_with('<') {
            return (true, Some("xml"));
        }
        if trimmed.starts_with('`') {
            return (true, Some("raw"));
        }
        if trimmed.starts_with("file,")
            || trimmed.starts_with("base64,")
            || trimmed.starts_with("hex,")
        {
            return (true, Some("file"));
        }

        // Section headers in request context are valid before body
        if trimmed.starts_with('[') && trimmed.ends_with(']') {
            continue;
        }

        // Anything else (headers, section content) - keep scanning
    }

    (false, None)
}

fn get_document_context(lines: &[&str], from_line: usize) -> DocumentContext {
    // Handle empty file
    if lines.is_empty() {
        return DocumentContext::BetweenEntries;
    }

    let mut in_section: Option<String> = None;
    let mut crossed_empty_line = false;

    // Clamp from_line to valid range (lines() doesn't include trailing empty lines)
    let max_line = lines.len() - 1;
    let start_line = from_line.min(max_line);

    // A blank line after a block's content may start a new request, but the first line
    // under a section header (`[Asserts]` just typed) belongs to that section.
    let current_line = lines.get(start_line).map(|l| l.trim()).unwrap_or("");
    let header_above = (0..start_line)
        .rev()
        .map(|i| lines[i].trim())
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .is_some_and(|l| l.starts_with('[') && l.ends_with(']'));
    if current_line.is_empty() && !(header_above && from_line <= max_line) {
        crossed_empty_line = true;
    }

    for i in (0..=start_line).rev() {
        let line = lines[i].trim();

        // Track empty lines - they can indicate block boundaries
        if line.is_empty() || line.starts_with('#') {
            if i < start_line {
                crossed_empty_line = true;
            }
            continue;
        }

        // Check for section
        if line.starts_with('[') && line.ends_with(']') {
            // If we crossed an empty line and found a response section,
            // we're starting a new block
            if crossed_empty_line && (line == "[Asserts]" || line == "[Captures]") {
                return DocumentContext::BetweenEntries;
            }
            if in_section.is_none() {
                in_section = Some(line.to_string());
            }
            // Keep looking back to find request/response context
            continue;
        }

        // Check for HTTP response line
        if line.starts_with("HTTP") {
            // If we crossed an empty line after HTTP response, new block starts
            if crossed_empty_line && in_section.is_none() {
                return DocumentContext::BetweenEntries;
            }
            if let Some(section) = in_section {
                return DocumentContext::InSection(section);
            }
            return DocumentContext::AfterResponseLine;
        }

        // Check for HTTP method (request line)
        if HTTP_METHODS.iter().any(|m| line.starts_with(m)) {
            if let Some(section) = in_section {
                return DocumentContext::InSection(section);
            }
            return DocumentContext::AfterRequestLine;
        }

        // Any other non-empty line means we're still in some context
        // (could be a header, body content, etc.)
    }

    // At the start of file or between entries
    DocumentContext::BetweenEntries
}

fn is_after_query(text: &str) -> bool {
    let query_keywords = [
        "status",
        "version",
        "url",
        "header",
        "cookie",
        "body",
        "bytes",
        "rawbytes",
        "xpath",
        "jsonpath",
        "regex",
        "variable",
        "duration",
        "sha256",
        "md5",
        "certificate",
        "ip",
        "redirects",
    ];
    for keyword in query_keywords {
        if text.starts_with(keyword) && text.len() > keyword.len() {
            return true;
        }
    }
    false
}

/// Check if cursor is inside a JSON object body (not array, not a variable `{{`)
fn is_in_json_body(lines: &[&str], current_line: usize) -> bool {
    // Track nesting with a stack: '{' for object, '[' for array
    // We scan forward from the start to accurately track nesting
    let mut stack: Vec<char> = Vec::new();

    for i in 0..=current_line {
        let line = lines.get(i).copied().unwrap_or("");
        let trimmed = line.trim();

        // Skip comments
        if trimmed.starts_with('#') {
            continue;
        }

        // If we hit a section (but not inside JSON), HTTP method, or response, reset
        if stack.is_empty() {
            if trimmed.starts_with("HTTP") {
                continue;
            }
            if HTTP_METHODS.iter().any(|m| trimmed.starts_with(m)) {
                continue;
            }
            // Section headers like [Options] - but only if we're not in JSON
            if trimmed.starts_with('[') && trimmed.ends_with(']') && !trimmed.contains('"') {
                continue;
            }
        }

        // Parse the line character by character
        // Vec<char> needed for indexed lookahead (e.g., chars[j+1])
        let chars: Vec<char> = line.chars().collect();
        let mut j = 0;
        while j < chars.len() {
            // Skip variable syntax {{...}}
            if j + 1 < chars.len() && chars[j] == '{' && chars[j + 1] == '{' {
                j += 2;
                while j + 1 < chars.len() && !(chars[j] == '}' && chars[j + 1] == '}') {
                    j += 1;
                }
                j += 2;
                continue;
            }
            // Skip strings
            if chars[j] == '"' {
                j += 1;
                while j < chars.len() && chars[j] != '"' {
                    if chars[j] == '\\' && j + 1 < chars.len() {
                        j += 1;
                    }
                    j += 1;
                }
                j += 1;
                continue;
            }

            if chars[j] == '{' {
                stack.push('{');
            } else if chars[j] == '[' {
                stack.push('[');
            } else if chars[j] == '}' {
                if stack.last() == Some(&'{') {
                    stack.pop();
                }
            } else if chars[j] == ']' && stack.last() == Some(&'[') {
                stack.pop();
            }
            j += 1;
        }
    }

    // We're in a JSON object if the innermost container is a brace
    stack.last() == Some(&'{')
}

/// Find JSON property keys already defined in the current body
/// Scans backward from cursor to the opening `{` to find `"key":` patterns
fn find_defined_json_keys(lines: &[&str], current_line: usize) -> Vec<String> {
    static KEY_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r#"^\s*"([^"]+)"\s*:"#).unwrap());

    let mut keys = Vec::new();
    let mut brace_depth: i32 = 0;

    for i in (0..current_line).rev() {
        let line = lines.get(i).copied().unwrap_or("");
        let trimmed = line.trim();

        // Track brace depth to stay in the top-level object
        // Scanning backwards: '{' means we're leaving a nesting level (decreasing depth),
        // '}' means entering one (increasing depth)
        for ch in trimmed.chars() {
            match ch {
                '{' => brace_depth -= 1,
                '}' => brace_depth += 1,
                _ => {}
            }
        }

        // We've gone past the opening brace
        if brace_depth < 0 {
            break;
        }

        // Only extract keys at the top level (brace_depth == 0)
        if brace_depth == 0 {
            if let Some(caps) = KEY_RE.captures(trimmed) {
                if let Some(m) = caps.get(1) {
                    keys.push(m.as_str().to_string());
                }
            }
        }
    }
    // And after the cursor, to the object's closing brace (keys written further down).
    let mut depth: i32 = 0;
    for line in lines.iter().skip(current_line + 1) {
        let trimmed = line.trim();
        if trimmed == "```" || is_http_method_line(trimmed) || trimmed.starts_with("HTTP") {
            break;
        }
        if depth == 0 {
            if let Some(m) = KEY_RE.captures(trimmed).and_then(|c| c.get(1)) {
                keys.push(m.as_str().to_string());
            }
        }
        for ch in trimmed.chars() {
            match ch {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
        }
        if depth < 0 {
            break;
        }
    }
    keys
}

/// Look up a default value from user-configurable type defaults.
/// Tries `type:format` first (e.g. `string:email`), then `type` alone.
fn lookup_type_default<'a>(
    defaults: Option<&'a serde_json::Map<String, serde_json::Value>>,
    type_name: &str,
    format: Option<&str>,
) -> Option<&'a serde_json::Value> {
    let map = defaults?;
    if let Some(fmt) = format {
        let key = format!("{}:{}", type_name, fmt);
        if let Some(val) = map.get(&key) {
            return Some(val);
        }
    }
    map.get(type_name)
}

/// Regex for matching JSON property keys: `"key":`
static JSON_PROP_KEY_RE: Lazy<Regex> = Lazy::new(|| Regex::new(r#""([^"]+)"\s*:"#).unwrap());

/// Extract the JSON property key name when the cursor is on a `"key":` pattern.
/// Returns `(key_name, start_col, end_col)` of the quoted key span, or `None`.
fn get_json_property_key_at_position(line: &str, col: usize) -> Option<(String, usize, usize)> {
    for m in JSON_PROP_KEY_RE.find_iter(line) {
        let start = m.start();
        // end_col is the position after the closing quote (before the colon/whitespace)
        // The match includes `"key" :`, we want just the `"key"` part
        if start >= line.len() {
            return None;
        }
        let caps = JSON_PROP_KEY_RE.captures(&line[start..])?;
        let key_match = caps.get(0)?;
        let key_name_match = caps.get(1)?;
        // The key span in the original line: from opening quote to closing quote (inclusive)
        let key_end = start + key_name_match.end() + 1; // +1 for closing quote
        if col >= start && col <= key_end {
            return Some((key_name_match.as_str().to_string(), start, key_end));
        }
        // Also check full match range for cursor positions on the colon
        let full_end = start + key_match.end();
        if col >= start && col < full_end {
            return Some((key_name_match.as_str().to_string(), start, key_end));
        }
    }
    None
}

/// Build a Markdown documentation string from schema property metadata.
/// Used by both completion `documentation` and hover content.
fn build_schema_property_docs(
    prop_name: &str,
    prop_schema: &serde_json::Value,
    schema_name: &str,
    is_required: bool,
) -> String {
    let mut parts = Vec::new();

    // Header: **"email"** — `string` (`email`)
    let prop_type = prop_schema
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("any");
    let format = prop_schema.get("format").and_then(|v| v.as_str());
    let header = if let Some(fmt) = format {
        format!("**\"{}\"** — `{}` (`{}`)", prop_name, prop_type, fmt)
    } else {
        format!("**\"{}\"** — `{}`", prop_name, prop_type)
    };
    parts.push(header);

    // Description or title
    if let Some(desc) = prop_schema.get("description").and_then(|v| v.as_str()) {
        parts.push(String::new());
        parts.push(desc.to_string());
    } else if let Some(title) = prop_schema.get("title").and_then(|v| v.as_str()) {
        parts.push(String::new());
        parts.push(title.to_string());
    }

    // Required status
    parts.push(String::new());
    parts.push(format!(
        "**Required:** {}",
        if is_required { "yes" } else { "no" }
    ));

    // Constraints
    let mut constraints = Vec::new();
    if let Some(v) = prop_schema.get("minLength").and_then(|v| v.as_u64()) {
        constraints.push(format!("minLength: {}", v));
    }
    if let Some(v) = prop_schema.get("maxLength").and_then(|v| v.as_u64()) {
        constraints.push(format!("maxLength: {}", v));
    }
    if let Some(v) = prop_schema.get("minimum") {
        if let Some(n) = v.as_f64() {
            if n == (n as i64) as f64 {
                constraints.push(format!("minimum: {}", n as i64));
            } else {
                constraints.push(format!("minimum: {}", n));
            }
        }
    }
    if let Some(v) = prop_schema.get("maximum") {
        if let Some(n) = v.as_f64() {
            if n == (n as i64) as f64 {
                constraints.push(format!("maximum: {}", n as i64));
            } else {
                constraints.push(format!("maximum: {}", n));
            }
        }
    }
    if let Some(pat) = prop_schema.get("pattern").and_then(|v| v.as_str()) {
        constraints.push(format!("pattern: `{}`", pat));
    }
    if !constraints.is_empty() {
        parts.push(format!("**Constraints:** {}", constraints.join(", ")));
    }

    // Enum values
    if let Some(enum_vals) = prop_schema.get("enum").and_then(|v| v.as_array()) {
        let vals: Vec<String> = enum_vals
            .iter()
            .filter_map(|v| match v {
                serde_json::Value::String(s) => Some(format!("`\"{}\"`", s)),
                serde_json::Value::Number(n) => Some(format!("`{}`", n)),
                serde_json::Value::Bool(b) => Some(format!("`{}`", b)),
                serde_json::Value::Null => Some("`null`".to_string()),
                _ => None,
            })
            .collect();
        parts.push(format!("**Enum:** {}", vals.join(", ")));
    }

    // Array items
    if prop_type == "array" {
        if let Some(items) = prop_schema.get("items") {
            let item_type = items.get("type").and_then(|v| v.as_str()).unwrap_or("any");
            let item_fmt = items.get("format").and_then(|v| v.as_str());
            if let Some(fmt) = item_fmt {
                parts.push(format!("**Items:** `{}` (`{}`)", item_type, fmt));
            } else {
                parts.push(format!("**Items:** `{}`", item_type));
            }
        }
    }

    // Default value
    if let Some(default) = prop_schema.get("default") {
        let val_str = match default {
            serde_json::Value::String(s) => format!("`\"{}\"`", s),
            other => format!("`{}`", other),
        };
        parts.push(format!("**Default:** {}", val_str));
    }

    // Example
    if let Some(example) = prop_schema.get("example") {
        let val_str = match example {
            serde_json::Value::String(s) => format!("`\"{}\"`", s),
            other => format!("`{}`", other),
        };
        parts.push(format!("**Example:** {}", val_str));
    }

    // Source schema
    parts.push(String::new());
    parts.push(format!("*from {}.schema.json*", schema_name));

    parts.join("\n")
}

/// Build a concise one-liner for completion `detail` field.
/// Examples: `string (email) — users`, `integer [1..12] — payment`, `string enum(3) — payment`
fn build_schema_detail_summary(prop_schema: &serde_json::Value, schema_name: &str) -> String {
    let prop_type = prop_schema
        .get("type")
        .and_then(|v| v.as_str())
        .unwrap_or("any");
    let format = prop_schema.get("format").and_then(|v| v.as_str());
    let enum_vals = prop_schema.get("enum").and_then(|v| v.as_array());
    let minimum = prop_schema.get("minimum").and_then(|v| v.as_f64());
    let maximum = prop_schema.get("maximum").and_then(|v| v.as_f64());

    let type_part = if let Some(enum_arr) = enum_vals {
        format!("{} enum({})", prop_type, enum_arr.len())
    } else if let (Some(min), Some(max)) = (minimum, maximum) {
        let min_str = if min == (min as i64) as f64 {
            format!("{}", min as i64)
        } else {
            format!("{}", min)
        };
        let max_str = if max == (max as i64) as f64 {
            format!("{}", max as i64)
        } else {
            format!("{}", max)
        };
        format!("{} [{}..{}]", prop_type, min_str, max_str)
    } else if let Some(fmt) = format {
        format!("{} ({})", prop_type, fmt)
    } else {
        prop_type.to_string()
    };

    format!("{}\u{2003}\u{2014} {}", type_part, schema_name)
}

/// Find the URL of the current HTTP entry based on cursor position
/// Looks backward from cursor to find the most recent HTTP method line
fn find_current_entry_url(lines: &[&str], current_line: usize) -> Option<String> {
    for i in (0..=current_line).rev() {
        let line = lines.get(i)?.trim();
        // Look for HTTP method line
        for method in HTTP_METHODS {
            if line.starts_with(method) && line.len() > method.len() {
                let rest = line[method.len()..].trim();
                if !rest.is_empty() {
                    return Some(rest.to_string());
                }
            }
        }
        // Stop if we hit a response (we've gone past the request)
        if line.starts_with("HTTP") {
            continue; // Skip HTTP response lines, keep looking
        }
    }
    None
}

/// Find the HTTP method of the current entry (e.g. "GET", "POST").
/// Scans backward from the current line to find the HTTP method line.
fn find_current_entry_method(lines: &[&str], current_line: usize) -> Option<String> {
    for i in (0..=current_line).rev() {
        let line = lines.get(i)?.trim();
        for method in HTTP_METHODS {
            if line.starts_with(method) && line.len() > method.len() {
                let rest = line[method.len()..].trim();
                if !rest.is_empty() {
                    return Some(method.to_string());
                }
            }
        }
        if line.starts_with("HTTP") {
            continue;
        }
    }
    None
}

/// The name typed so far of a `{{variable}}` that is still open before the cursor.
fn open_variable(before: &str) -> Option<&str> {
    let name = before[before.rfind("{{")? + 2..].trim_start();
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        .then_some(name)
}

fn get_completion_context(content: &str, position: Position) -> CompletionContext {
    let lines: Vec<&str> = content.lines().collect();
    let line_num = position.line as usize;

    let current_line = lines.get(line_num).copied().unwrap_or("");
    let col = byte_col(current_line, position.character);
    let text_before_cursor = &current_line[..col];
    let trimmed = text_before_cursor.trim();

    // Check for HTTP response line - user typing "HTTP" or "HTTP " or "HTTP/1.1 "
    if trimmed.starts_with("HTTP") {
        // After "HTTP " or "HTTP/x.x " -> show status codes
        if text_before_cursor.trim_start().contains(' ') {
            return CompletionContext::HttpStatus;
        }
        // Full "HTTP" or "HTTP/" -> show versions
        return CompletionContext::HttpVersion;
    }

    // Inside a variable of the URL only variables fit (`GET {{ho`).
    if open_variable(text_before_cursor).is_some_and(|name| !name.is_empty())
        && !trimmed.starts_with("{{")
    {
        return CompletionContext::VariableAfterDoubleBrace;
    }

    // Check for URL completion after HTTP method (e.g., "GET", "GET ", "POST {{host}}")
    let trimmed_upper = trimmed.to_uppercase();
    for method in HTTP_METHODS {
        if trimmed_upper.starts_with(method) {
            let after_method = &trimmed[method.len()..];
            // Trigger if: exactly the method, or method followed by space/content
            if after_method.is_empty() || after_method.starts_with(' ') {
                return CompletionContext::MethodUrl;
            }
        }
    }

    // File body completion (after file,). base64, and hex, take inline bytes, not paths.
    if text_before_cursor.ends_with("file,")
        || (text_before_cursor.contains("file,") && !text_before_cursor.contains(';'))
    {
        return CompletionContext::FileBody;
    }
    if (text_before_cursor.contains("base64,") || text_before_cursor.contains("hex,"))
        && !text_before_cursor.contains(';')
    {
        return CompletionContext::InlineBytes;
    }

    // A half-typed variable, as in `{{to` or `{{to|}}`.
    if open_variable(text_before_cursor).is_some() && !trimmed.starts_with("{{") {
        return CompletionContext::VariableAfterDoubleBrace;
    }

    // {{ at line start is not valid Hurl syntax - suppress completions
    if trimmed.starts_with("{{") {
        return CompletionContext::General;
    }
    // Variable completion - {{ inline always means variable/template syntax
    if text_before_cursor.ends_with("{{") {
        return CompletionContext::VariableAfterDoubleBrace;
    }
    // Single { NOT at line start = variable start
    if text_before_cursor.ends_with('{') && !trimmed.starts_with('{') {
        return CompletionContext::VariableAfterSingleBrace;
    }

    // Determine document context first - we need this to validate body positions
    let doc_context = get_document_context(&lines, line_num);
    let (body_started, body_type) = has_body_started(&lines, line_num);

    // Body type detection at line start - ONLY valid after request line, before body
    // Hurl grammar: METHOD URL \n [headers] \n [body] \n HTTP status
    if trimmed.starts_with('{') && !trimmed.starts_with("{{") {
        // Just typed `{` at line start - offer schema snippets
        if trimmed == "{"
            && matches!(doc_context, DocumentContext::AfterRequestLine)
            && !body_started
        {
            return CompletionContext::JsonBodyStart;
        }
        // Check if this is inside an existing JSON body or starting a new one
        if body_started && body_type == Some("json") {
            return CompletionContext::JsonBody;
        }
        // Starting new JSON body - only valid if after request and no body yet
        if matches!(doc_context, DocumentContext::AfterRequestLine) && !body_started {
            return CompletionContext::JsonBody;
        }
        // Invalid position - but still show JSON completions if user is typing
        if is_in_json_body(&lines, line_num) {
            return CompletionContext::JsonBody;
        }
    }

    if trimmed.starts_with('<') {
        // Just typed `<` at line start - offer XML body
        if trimmed == "<"
            && matches!(doc_context, DocumentContext::AfterRequestLine)
            && !body_started
        {
            return CompletionContext::XmlBodyStart;
        }
        // Starting XML body - only valid if after request and no body yet
        if matches!(doc_context, DocumentContext::AfterRequestLine) && !body_started {
            return CompletionContext::XmlBody;
        }
    }

    if trimmed.starts_with('`') {
        // Starting raw string body - only valid if after request and no body yet
        if matches!(doc_context, DocumentContext::AfterRequestLine) && !body_started {
            return CompletionContext::RawStringBody;
        }
    }

    // Section completion - [ at line start
    if text_before_cursor.ends_with('[') && !trimmed.starts_with('[') {
        return CompletionContext::Section;
    }
    if trimmed == "[" {
        return CompletionContext::Section;
    }
    // `[Qu` (with or without the auto-closed `]` after the cursor): still a section name.
    if let Some(name) = trimmed.strip_prefix('[') {
        if !name.is_empty() && name.chars().all(|c| c.is_ascii_alphabetic()) {
            return CompletionContext::Section;
        }
    }

    // Empty line or just starting to type
    if trimmed.is_empty() {
        return match doc_context {
            DocumentContext::AfterRequestLine => {
                // Only show AfterRequest (headers + body options) if body hasn't started
                if body_started {
                    if is_in_json_body(&lines, line_num) {
                        CompletionContext::JsonBody
                    } else {
                        CompletionContext::General // After body, nothing useful to suggest
                    }
                } else {
                    CompletionContext::AfterRequest
                }
            }
            // Response sections ([Asserts], [Captures]...) or a new request.
            DocumentContext::AfterResponseLine => CompletionContext::AfterResponse,
            DocumentContext::InSection(ref s) => match s.as_str() {
                "[Asserts]" => CompletionContext::InAsserts,
                "[Captures]" => CompletionContext::InCaptures,
                "[Options]" => CompletionContext::InOptions,
                "[Query]" | "[QueryStringParams]" => CompletionContext::InQueryParams,
                "[Form]" | "[FormParams]" => CompletionContext::InFormParams,
                "[Multipart]" | "[MultipartFormData]" => CompletionContext::InMultipart,
                "[BasicAuth]" => CompletionContext::InBasicAuth,
                "[Cookies]" => CompletionContext::InCookies,
                _ => CompletionContext::LineStart,
            },
            DocumentContext::BetweenEntries => CompletionContext::LineStart,
        };
    }

    // Check for query/assert context (inside [Asserts] after a query keyword)
    if let DocumentContext::InSection(ref s) = doc_context {
        if s == "[Asserts]" {
            if is_after_query(trimmed) {
                return CompletionContext::AfterQuery;
            }
            return CompletionContext::InAsserts;
        }
        if s == "[Captures]" {
            return CompletionContext::InCaptures;
        }
        if s == "[Options]" {
            return CompletionContext::InOptions;
        }
    }

    // Inside JSON body - check nesting
    if is_in_json_body(&lines, line_num) {
        return CompletionContext::JsonBody;
    }

    // Check for header value context - only if body hasn't started
    if !body_started {
        if let Some(colon_pos) = text_before_cursor.find(':') {
            let before_colon = text_before_cursor[..colon_pos].trim();
            let header_lower = before_colon.to_lowercase();

            // Only process if it looks like a header (not a section, URL, or option)
            if !before_colon.is_empty()
                && !before_colon.starts_with('[')
                && !before_colon.contains(' ')
                && !before_colon.contains('/')
            {
                return match header_lower.as_str() {
                    "content-type" | "accept" => CompletionContext::ContentTypeValue,
                    "accept-encoding" | "content-encoding" => {
                        CompletionContext::AcceptEncodingValue
                    }
                    "cache-control" => CompletionContext::CacheControlValue,
                    "authorization" => CompletionContext::AuthorizationValue,
                    "connection" => CompletionContext::ConnectionValue,
                    "accept-language" => CompletionContext::AcceptLanguageValue,
                    "content-disposition" => CompletionContext::ContentDispositionValue,
                    _ => CompletionContext::General, // Unknown header - just variables
                };
            }
        }
    }

    // Cookie attribute context
    if trimmed.contains("cookie \"") && text_before_cursor.ends_with('[') {
        return CompletionContext::CookieAttribute;
    }

    // Certificate attribute context
    if trimmed.starts_with("certificate ") && !trimmed.contains('"') {
        return CompletionContext::CertificateAttribute;
    }

    // After request line - show headers only if body hasn't started
    if let DocumentContext::AfterRequestLine = doc_context {
        if !body_started {
            return CompletionContext::InHeaders;
        }
    }

    // After response line with some text typed - could be starting new request
    if let DocumentContext::AfterResponseLine = doc_context {
        // User is typing something - check if it looks like a method or HTTP
        let upper = trimmed.to_uppercase();
        if upper.starts_with("HTTP") || "HTTP".starts_with(&upper) {
            return CompletionContext::LineStart;
        }
        for method in HTTP_METHODS {
            if method.starts_with(&upper) || upper.starts_with(method) {
                return CompletionContext::LineStart;
            }
        }
    }

    // Between entries (start of file or after complete request/response)
    if let DocumentContext::BetweenEntries = doc_context {
        // User is typing something - check if it looks like a method or HTTP
        let upper = trimmed.to_uppercase();
        if upper.starts_with("HTTP") || "HTTP".starts_with(&upper) {
            return CompletionContext::LineStart;
        }
        for method in HTTP_METHODS {
            if method.starts_with(&upper) || upper.starts_with(method) {
                return CompletionContext::LineStart;
            }
        }
    }

    // Default to general (variables)
    CompletionContext::General
}

// ============================================================================
// Language Server
// ============================================================================

/// If the text before the cursor ends inside `jsonpath "$...`, returns the path typed so far.
fn jsonpath_prefix(text_before_cursor: &str) -> Option<&str> {
    let start = text_before_cursor.rfind("jsonpath \"")? + "jsonpath \"".len();
    let path = &text_before_cursor[start..];
    (path.starts_with('$') && !path.contains('"')).then_some(path)
}

/// The XPath typed so far when the cursor is inside `xpath "/...`.
fn xpath_prefix(text_before_cursor: &str) -> Option<&str> {
    let start = text_before_cursor.rfind("xpath \"")? + "xpath \"".len();
    let path = &text_before_cursor[start..];
    (path.starts_with('/') && !path.contains('"')).then_some(path)
}

/// The header name typed so far when the cursor is inside `header "...` of an assert
/// or capture.
fn header_prefix(text_before_cursor: &str) -> Option<&str> {
    let trimmed = text_before_cursor.trim_start();
    let start = trimmed.rfind("header \"")? + "header \"".len();
    let name = &trimmed[start..];
    (!name.contains('"')).then_some(name)
}

/// An element of a cached XML or HTML body: its name and children.
#[derive(Debug, Default)]
struct XmlNode {
    name: String,
    children: Vec<XmlNode>,
}

/// The element tree of `xml`, under a nameless document node. Stops at the first error.
fn xml_tree(xml: &str) -> XmlNode {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().check_end_names = false;
    let mut stack = vec![XmlNode::default()];
    let mut seen = 0;
    loop {
        match reader.read_event() {
            Ok(Event::Start(e)) => {
                let name = e.local_name().into_inner().to_string();
                stack.push(XmlNode {
                    name,
                    children: Vec::new(),
                });
            }
            Ok(Event::Empty(e)) => {
                let name = e.local_name().into_inner().to_string();
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(XmlNode {
                        name,
                        children: Vec::new(),
                    });
                }
            }
            Ok(Event::End(_)) if stack.len() > 1 => {
                let done = stack.pop().unwrap_or_default();
                if let Some(parent) = stack.last_mut() {
                    parent.children.push(done);
                }
            }
            Ok(Event::Eof) | Err(_) => break,
            _ => {}
        }
        seen += 1;
        if seen > 100_000 {
            break;
        }
    }
    while stack.len() > 1 {
        let done = stack.pop().unwrap_or_default();
        if let Some(parent) = stack.last_mut() {
            parent.children.push(done);
        }
    }
    stack.pop().unwrap_or_default()
}

/// Element names to complete at the end of a typed XPath, from the cached body's elements.
/// Follows simple absolute paths (`/a/b[1]/c`); after `//` offers every element name.
fn xpath_completions(xml: &str, typed: &str) -> Vec<CompletionItem> {
    let tree = xml_tree(xml);
    let (path, partial) = typed.rsplit_once('/').unwrap_or(("", typed));
    let mut names: Vec<String> = Vec::new();
    if typed.contains("//") {
        fn all(node: &XmlNode, out: &mut Vec<String>) {
            for c in &node.children {
                out.push(c.name.clone());
                all(c, out);
            }
        }
        all(&tree, &mut names);
    } else {
        let mut level: Vec<&XmlNode> = vec![&tree];
        for seg in path.split('/').filter(|s| !s.is_empty()) {
            let name = seg.split('[').next().unwrap_or(seg);
            level = level
                .iter()
                .flat_map(|n| n.children.iter())
                .filter(|c| name == "*" || c.name == name)
                .collect();
        }
        names = level
            .iter()
            .flat_map(|n| n.children.iter().map(|c| c.name.clone()))
            .collect();
    }
    names.sort();
    names.dedup();
    names
        .into_iter()
        .filter(|n| n.starts_with(partial))
        .map(|n| CompletionItem {
            label: n,
            kind: Some(CompletionItemKind::FIELD),
            documentation: Some(Documentation::String(
                "From the last response of this request".to_string(),
            )),
            ..Default::default()
        })
        .collect()
}

/// Header names of the cached response that start with `typed`.
fn header_completions(headers: &[CachedHeader], typed: &str) -> Vec<CompletionItem> {
    let mut seen = std::collections::HashSet::new();
    headers
        .iter()
        .filter(|h| h.name.to_lowercase().starts_with(&typed.to_lowercase()))
        .filter(|h| seen.insert(h.name.to_lowercase()))
        .map(|h| CompletionItem {
            label: h.name.clone(),
            kind: Some(CompletionItemKind::FIELD),
            detail: Some(h.value.clone()),
            documentation: Some(Documentation::String(
                "From the last response of this request".to_string(),
            )),
            ..Default::default()
        })
        .collect()
}

/// One step of a JSONPath as typed in an assert or capture.
#[derive(Debug, PartialEq)]
enum PathStep {
    Key(String),
    Index(usize),
    Wildcard,
}

/// Splits a typed JSONPath into its complete steps and the partial key after the last `.`.
/// Returns `None` for paths this simple walker does not follow (filters, recursive descent).
fn parse_typed_jsonpath(path: &str) -> Option<(Vec<PathStep>, String)> {
    let mut rest = path.strip_prefix('$')?;
    let mut steps = Vec::new();
    loop {
        if rest.is_empty() {
            return Some((steps, String::new()));
        }
        if let Some(after) = rest.strip_prefix('.') {
            if after.starts_with('.') {
                return None;
            }
            let end = after.find(['.', '[']).unwrap_or(after.len());
            if end == after.len() {
                return Some((steps, after.to_string()));
            }
            steps.push(PathStep::Key(after[..end].to_string()));
            rest = &after[end..];
        } else {
            let after = rest.strip_prefix('[')?;
            let close = after.find(']')?;
            let inner = after[..close].trim();
            let step = if inner == "*" {
                PathStep::Wildcard
            } else if let Ok(i) = inner.parse::<usize>() {
                PathStep::Index(i)
            } else {
                let quoted = inner
                    .strip_prefix('\'')
                    .and_then(|k| k.strip_suffix('\''))?;
                PathStep::Key(quoted.to_string())
            };
            steps.push(step);
            rest = &after[close + 1..];
        }
    }
}

/// Follows `steps` into `value`; a wildcard or index on an array takes that (or the first) element.
fn walk_json<'a>(
    value: &'a serde_json::Value,
    steps: &[PathStep],
) -> Option<&'a serde_json::Value> {
    steps.iter().try_fold(value, |v, step| match (step, v) {
        (PathStep::Key(k), serde_json::Value::Object(m)) => m.get(k),
        (PathStep::Index(i), serde_json::Value::Array(a)) => a.get(*i),
        (PathStep::Wildcard, serde_json::Value::Array(a)) => a.first(),
        _ => None,
    })
}

/// A short description of a JSON value for completion details.
fn json_preview(value: &serde_json::Value) -> String {
    match value {
        serde_json::Value::Object(m) => format!("object ({} keys)", m.len()),
        serde_json::Value::Array(a) => format!("array ({} items)", a.len()),
        serde_json::Value::String(s) if s.chars().count() > 40 => {
            format!("\"{}…\"", s.chars().take(40).collect::<String>())
        }
        other => other.to_string(),
    }
}

/// Completion items for the keys under the typed path, from the entry's last response body.
/// A JSON value with the shape a schema describes: each object property, one item
/// per array, and a sample scalar of each type. Local `$ref`s, `allOf` and the first
/// `oneOf`/`anyOf` branch are followed.
fn schema_skeleton(
    schema: &serde_json::Value,
    root: &serde_json::Value,
    depth: usize,
) -> serde_json::Value {
    use serde_json::{json, Map, Value};
    if depth > 10 {
        return Value::Null;
    }
    if let Some(r) = schema.get("$ref").and_then(Value::as_str) {
        if let Some(target) = r.strip_prefix('#').and_then(|p| root.pointer(p)) {
            return schema_skeleton(target, root, depth + 1);
        }
        return Value::Null;
    }
    if let Some(all) = schema.get("allOf").and_then(Value::as_array) {
        let mut merged = Map::new();
        for part in all {
            if let Value::Object(m) = schema_skeleton(part, root, depth + 1) {
                merged.extend(m);
            }
        }
        if let Value::Object(m) = schema_skeleton(
            &json!({"properties": schema.get("properties").cloned().unwrap_or(Value::Null)}),
            root,
            depth + 1,
        ) {
            merged.extend(m);
        }
        return Value::Object(merged);
    }
    for key in ["oneOf", "anyOf"] {
        if let Some(first) = schema
            .get(key)
            .and_then(Value::as_array)
            .and_then(|a| a.first())
        {
            return schema_skeleton(first, root, depth + 1);
        }
    }
    let ty = schema.get("type").and_then(|t| match t {
        Value::String(s) => Some(s.as_str()),
        Value::Array(a) => a.iter().filter_map(Value::as_str).find(|s| *s != "null"),
        _ => None,
    });
    match ty {
        Some("array") => Value::Array(vec![schema_skeleton(
            schema.get("items").unwrap_or(&Value::Null),
            root,
            depth + 1,
        )]),
        Some("string") => Value::String(String::new()),
        Some("integer") | Some("number") => json!(0),
        Some("boolean") => Value::Bool(true),
        _ => match schema.get("properties").and_then(Value::as_object) {
            Some(props) => Value::Object(
                props
                    .iter()
                    .map(|(k, v)| (k.clone(), schema_skeleton(v, root, depth + 1)))
                    .collect(),
            ),
            None if ty == Some("object") => Value::Object(Map::new()),
            None => Value::Null,
        },
    }
}

fn jsonpath_completions(body: &serde_json::Value, typed: &str) -> Vec<CompletionItem> {
    let Some((steps, _partial)) = parse_typed_jsonpath(typed) else {
        return Vec::new();
    };
    match walk_json(body, &steps) {
        Some(serde_json::Value::Object(map)) => map
            .iter()
            .map(|(k, v)| {
                let simple =
                    !k.is_empty() && k.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
                CompletionItem {
                    label: k.clone(),
                    kind: Some(CompletionItemKind::FIELD),
                    detail: Some(json_preview(v)),
                    documentation: Some(Documentation::String(
                        "From the last response of this request".to_string(),
                    )),
                    insert_text: Some(if simple {
                        k.clone()
                    } else {
                        format!("['{}']", k.replace('\'', "\\'"))
                    }),
                    ..Default::default()
                }
            })
            .collect(),
        Some(serde_json::Value::Array(items)) => vec![
            CompletionItem {
                label: "[0]".to_string(),
                kind: Some(CompletionItemKind::FIELD),
                detail: Some(format!("first of {} items", items.len())),
                ..Default::default()
            },
            CompletionItem {
                label: "[*]".to_string(),
                kind: Some(CompletionItemKind::FIELD),
                detail: Some("every item".to_string()),
                ..Default::default()
            },
        ],
        _ => Vec::new(),
    }
}

/// Maps a process environment variable to the Hurl variable it defines, as Hurl does:
/// `HURL_VARIABLE_x` and `HURL_SECRET_x` define `x` (a secret's value is masked). Other
/// `HURL_*` names are Hurl's options (`HURL_VERBOSE`) or hurl-tools' own (`HURL_TOOLS_LOG`)
/// and define no variable.
fn system_variable(key: &str, value: String) -> Option<(String, String)> {
    if let Some(name) = key.strip_prefix("HURL_SECRET_") {
        return (!name.is_empty()).then(|| (name.to_string(), "<secret>".to_string()));
    }
    let name = key.strip_prefix("HURL_VARIABLE_")?;
    (!name.is_empty()).then(|| (name.to_string(), value))
}

#[derive(Debug)]
struct HurlLanguageServer {
    client: Client,
    /// Variables indexed by workspace root, then by variable name
    variables: DashMap<String, HashMap<String, VariableInfo>>,
    documents: DashMap<String, String>,
    /// Profiles indexed by workspace root
    profiles: DashMap<String, Vec<String>>,
    /// The profile each project runs with, by project root, as the client selects it
    /// (`activeProfiles` initialization option, `hurl/activeProfile` notification).
    /// A project without one runs without a profile.
    active_profiles: DashMap<String, String>,
    /// JSON schemas indexed by workspace root
    schemas: DashMap<String, SchemaCache>,
    /// Whether to report failed asserts from `.hurl/cache/` as diagnostics. Clients that
    /// report run results themselves (the VS Code extension) turn it off with the
    /// `runDiagnostics: false` initialization option, so a failure shows once.
    cache_diagnostics: std::sync::atomic::AtomicBool,
}

impl HurlLanguageServer {
    fn new(client: Client) -> Self {
        Self {
            client,
            variables: DashMap::new(),
            documents: DashMap::new(),
            profiles: DashMap::new(),
            active_profiles: DashMap::new(),
            schemas: DashMap::new(),
            cache_diagnostics: std::sync::atomic::AtomicBool::new(true),
        }
    }

    // ========================================================================
    // Schema Loading
    // ========================================================================

    /// Reload schemas for the workspace that contains the given file path.
    /// Clears the cached schemas so they are re-read from disk on next use.
    async fn reload_schemas(&self, changed_path: &str) {
        // Find which workspace root owns this path and clear its cache
        let matching_root: Option<String> = self
            .schemas
            .iter()
            .find(|entry| changed_path.starts_with(entry.key().as_str()))
            .map(|entry| entry.key().clone());

        if let Some(root_key) = matching_root {
            self.schemas.remove(&root_key);
            log(&format!("Schema cache cleared for workspace: {}", root_key));
        } else {
            // Fallback: clear all schema caches
            self.schemas.clear();
            log("Schema cache cleared (all workspaces)");
        }
        self.client
            .log_message(MessageType::INFO, "Schemas reloaded")
            .await;
    }

    /// Load JSON schemas from .hurl/schemas/ directory
    fn load_schemas(&self, root: &Path) -> SchemaCache {
        let mut cache = SchemaCache::default();
        let schemas_dir = root.join(".hurl/schemas");

        if !schemas_dir.exists() {
            return cache;
        }

        // Load request schemas from .hurl/schemas/request/
        let request_dir = schemas_dir.join("request");
        if request_dir.exists() {
            self.load_schemas_from_dir(&request_dir, &mut cache.request_schemas);
        }

        // Load response schemas from .hurl/schemas/response/
        let response_dir = schemas_dir.join("response");
        if response_dir.exists() {
            self.load_schemas_from_dir(&response_dir, &mut cache.response_schemas);
        }

        // Schemas written by `hurl-tools sync`: `<source>.<op>.request.schema.json` for
        // request bodies, `<source>.<op>.<status>.schema.json` for responses.
        let generated_dir = schemas_dir.join("generated");
        if let Ok(entries) = fs::read_dir(&generated_dir) {
            let mut files: Vec<_> = entries.flatten().map(|e| e.path()).collect();
            files.sort();
            for path in files {
                let name = path
                    .file_name()
                    .map(|f| f.to_string_lossy().to_string())
                    .unwrap_or_default();
                if !name.ends_with(".schema.json") {
                    continue;
                }
                if let Some(pair) = self.load_schema_with_metadata(&path) {
                    if name.ends_with(".request.schema.json") {
                        cache.request_schemas.push(pair);
                    } else {
                        cache.response_schemas.push(pair);
                    }
                }
            }
        }

        // Also check for a mapping file: .hurl/schemas/mappings.json
        let mappings_path = schemas_dir.join("mappings.json");
        if mappings_path.exists() {
            if let Ok(content) = fs::read_to_string(&mappings_path) {
                if let Ok(mappings) = serde_json::from_str::<SchemaMappingsFile>(&content) {
                    for mapping in mappings.request {
                        let schema_path = schemas_dir.join(&mapping.schema);
                        if let Some(loaded) = self.load_schema_file(&schema_path) {
                            cache.request_schemas.push((mapping, loaded));
                        }
                    }
                    for mapping in mappings.response {
                        let schema_path = schemas_dir.join(&mapping.schema);
                        if let Some(loaded) = self.load_schema_file(&schema_path) {
                            cache.response_schemas.push((mapping, loaded));
                        }
                    }
                }
            }
        }

        // Load user-configurable type defaults from defaults.schema.json
        let defaults_path = schemas_dir.join("defaults.schema.json");
        if defaults_path.exists() {
            if let Ok(content) = fs::read_to_string(&defaults_path) {
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&content) {
                    if let Some(map) = val.as_object() {
                        cache.type_defaults = Some(map.clone());
                    }
                }
            }
        }

        cache
    }

    /// Load schemas from a directory, extracting URL pattern from schema metadata
    fn load_schemas_from_dir(&self, dir: &Path, schemas: &mut Vec<(SchemaMapping, LoadedSchema)>) {
        let Ok(entries) = fs::read_dir(dir) else {
            return;
        };

        for entry in entries.flatten() {
            let path = entry.path();
            let filename = path
                .file_name()
                .map(|f| f.to_string_lossy().to_string())
                .unwrap_or_default();
            if filename.ends_with(".schema.json") {
                if let Some((mapping, loaded)) = self.load_schema_with_metadata(&path) {
                    schemas.push((mapping, loaded));
                }
            }
        }
    }

    /// Load schema file and extract mapping from metadata fields
    ///
    /// Supports these fields in the schema:
    /// - `x-url`: URL pattern (glob) to match against request URLs
    /// - `x-content-type`: Content-Type to match (optional, defaults to application/json)
    ///
    /// Falls back to filename as URL pattern if `x-url` not specified.
    fn load_schema_with_metadata(&self, path: &Path) -> Option<(SchemaMapping, LoadedSchema)> {
        let content = fs::read_to_string(path).ok()?;
        let schema_value: serde_json::Value = serde_json::from_str(&content).ok()?;

        // Extract metadata from schema
        let url_pattern = schema_value
            .get("x-url")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                // Fallback: use filename as pattern (strip .schema.json suffix)
                let pattern = path
                    .file_name()
                    .map(|s| {
                        let name = s.to_string_lossy().to_string();
                        name.trim_end_matches(".schema.json")
                            .trim_end_matches(".json")
                            .to_string()
                    })
                    .unwrap_or_default();
                format!("**/{}", pattern)
            });

        let content_type = schema_value
            .get("x-content-type")
            .and_then(|v| v.as_str())
            .map(|s| s.to_string())
            .or_else(|| Some("application/json".to_string()));

        // `x-method` is what `hurl-tools sync` writes; `x-http-method` the older name.
        let http_method = schema_value
            .get("x-http-method")
            .or_else(|| schema_value.get("x-method"))
            .and_then(|v| v.as_str())
            .map(|s| s.to_uppercase());

        let validator = jsonschema::validator_for(&schema_value).ok()?;

        let mapping = SchemaMapping {
            url_pattern,
            content_type,
            http_method,
            schema: path
                .file_name()
                .map(|s| s.to_string_lossy().to_string())
                .unwrap_or_default(),
        };

        Some((
            mapping,
            LoadedSchema {
                validator,
                schema_json: schema_value,
                path: path.to_path_buf(),
            },
        ))
    }

    /// Load and compile a single schema file (without metadata extraction)
    fn load_schema_file(&self, path: &Path) -> Option<LoadedSchema> {
        let content = fs::read_to_string(path).ok()?;
        let schema_value: serde_json::Value = serde_json::from_str(&content).ok()?;
        let validator = jsonschema::validator_for(&schema_value).ok()?;
        Some(LoadedSchema {
            validator,
            schema_json: schema_value,
            path: path.to_path_buf(),
        })
    }

    /// Find matching schema for a URL, content type, and HTTP method
    fn find_schema<'a>(
        &self,
        schemas: &'a [(SchemaMapping, LoadedSchema)],
        url: &str,
        content_type: Option<&str>,
        http_method: Option<&str>,
    ) -> Option<&'a LoadedSchema> {
        for (mapping, schema) in schemas {
            // Check content type if specified
            if let Some(ref ct) = mapping.content_type {
                if let Some(actual_ct) = content_type {
                    if !actual_ct.contains(ct) {
                        continue;
                    }
                }
            }

            // Check HTTP method filter
            match (&mapping.http_method, http_method) {
                (None, _) => {}              // No method filter on schema — matches all methods
                (Some(_), None) => continue, // Schema requires specific method but request has none
                (Some(expected), Some(actual)) => {
                    if !expected.eq_ignore_ascii_case(actual) {
                        continue;
                    }
                }
            }

            // Check URL pattern (simple glob matching)
            if self.url_matches_pattern(url, &mapping.url_pattern) {
                return Some(schema);
            }
        }
        None
    }

    /// Simple glob-style pattern matching for URLs
    fn url_matches_pattern(&self, url: &str, pattern: &str) -> bool {
        url_matches_pattern(url, pattern)
    }

    /// Validate JSON and XML bodies for syntax and against schemas
    fn validate_bodies(
        &self,
        hurl_file: &hurl_core::ast::HurlFile,
        workspace_root: &Path,
        lines: &[&str],
    ) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();

        // Load schemas for this workspace
        let root_key = workspace_root.to_string_lossy().to_string();
        let schemas = self
            .schemas
            .entry(root_key.clone())
            .or_insert_with(|| self.load_schemas(workspace_root));

        for entry in &hurl_file.entries {
            let request = &entry.request;

            // Get URL and method from request
            let url = request.url.to_source().to_string();
            let method = request.method.to_string();

            // Get Content-Type from headers
            let content_type = request
                .headers
                .iter()
                .find(|h| {
                    h.key
                        .to_source()
                        .to_string()
                        .eq_ignore_ascii_case("content-type")
                })
                .map(|h| h.value.to_source().to_string());

            // [Query] against the operation's parameters in the synced API description.
            let ops = query_params::operations(workspace_root);
            if let Some(op) = query_params::match_operation(&ops, &method, &url) {
                let request_line = request.source_info.start.line.saturating_sub(1) as u32;
                let section_line = request
                    .sections
                    .iter()
                    .find(|s| matches!(s.value, hurl_core::ast::SectionValue::QueryParams(..)))
                    .map(|s| s.source_info.start.line.saturating_sub(1) as u32);
                let written = section_line
                    .map(|l| query_params::written_in_section(lines, l as usize))
                    .unwrap_or_default();
                diagnostics.extend(query_params::diagnostics(
                    op,
                    &written,
                    &url,
                    section_line.unwrap_or(request_line),
                ));
            }

            // [Form] and [Multipart] fields against a schema for that media type.
            let sections: Vec<hurl_core::ast::SectionValue> =
                request.sections.iter().map(|s| s.value.clone()).collect();
            if let Some((media, fields)) = payloads::form_fields(&sections) {
                let section_line = request
                    .sections
                    .iter()
                    .find(|s| {
                        matches!(
                            s.value,
                            hurl_core::ast::SectionValue::FormParams(..)
                                | hurl_core::ast::SectionValue::MultipartFormData(..)
                        )
                    })
                    .map(|s| s.source_info.start.line.saturating_sub(1) as u32)
                    .unwrap_or(0);
                if let Some(schema) =
                    self.find_schema(&schemas.request_schemas, &url, Some(media), Some(&method))
                {
                    diagnostics.extend(payloads::form_field_diagnostics(
                        &schema.schema_json,
                        &fields,
                        section_line,
                        &payloads::schema_name(&schema.path),
                    ));
                }
            }

            // Validate request body
            if let Some(ref body) = request.body {
                let body_line = body.space0.source_info.start.line;

                match &body.value {
                    // JSON body validation
                    // Inline JSON and ```json blocks.
                    value if payloads::json_body_text(value).is_some() => {
                        let json_str = payloads::json_body_text(value).unwrap_or_default();

                        // Skip if contains template variables (can't validate)
                        if json_str.contains("{{") {
                            continue;
                        }

                        // First: validate JSON syntax
                        let json_result: std::result::Result<serde_json::Value, _> =
                            serde_json::from_str(&json_str);

                        match json_result {
                            Ok(json_val) => {
                                // JSON is valid, now check schema if available
                                // Hurl sends JSON bodies as application/json when no header says otherwise.
                                if let Some(schema) = self.find_schema(
                                    &schemas.request_schemas,
                                    &url,
                                    content_type.as_deref().or(Some("application/json")),
                                    Some(&method),
                                ) {
                                    let errors: Vec<_> =
                                        schema.validator.iter_errors(&json_val).collect();

                                    for (i, error) in errors.iter().enumerate() {
                                        if i >= 5 {
                                            break;
                                        }

                                        diagnostics.push(Diagnostic {
                                            range: Range {
                                                start: Position {
                                                    line: body_line.saturating_sub(1) as u32,
                                                    character: 0,
                                                },
                                                end: Position {
                                                    line: body_line.saturating_sub(1) as u32,
                                                    character: 100,
                                                },
                                            },
                                            severity: Some(DiagnosticSeverity::ERROR),
                                            source: Some("hurl-schema".to_string()),
                                            code: Some(NumberOrString::String("S001".to_string())),
                                            message: format!(
                                                "Schema validation: {} (path: {})",
                                                error, error.instance_path
                                            ),
                                            ..Default::default()
                                        });
                                    }
                                }
                            }
                            Err(e) => {
                                // JSON syntax error
                                diagnostics.push(Diagnostic {
                                    range: Range {
                                        start: Position {
                                            line: body_line.saturating_sub(1) as u32,
                                            character: 0,
                                        },
                                        end: Position {
                                            line: body_line.saturating_sub(1) as u32,
                                            character: 100,
                                        },
                                    },
                                    severity: Some(DiagnosticSeverity::ERROR),
                                    source: Some("hurl-json".to_string()),
                                    code: Some(NumberOrString::String("J001".to_string())),
                                    message: format!("Invalid JSON syntax: {}", e),
                                    ..Default::default()
                                });
                            }
                        }
                    }

                    // XML body validation
                    hurl_core::ast::Bytes::Xml(xml_str) => {
                        // Hurl sends an XML body as written: `{{name}}` there is not
                        // filled in. Say so, and skip the syntax check (it can't parse).
                        if xml_str.contains("{{") {
                            diagnostics.extend(xml_template_hints(
                                xml_str,
                                body_line.saturating_sub(1),
                                lines,
                            ));
                            continue;
                        }

                        // Validate XML well-formedness
                        if let Err(e) = self.validate_xml_syntax(xml_str) {
                            diagnostics.push(Diagnostic {
                                range: Range {
                                    start: Position {
                                        line: body_line.saturating_sub(1) as u32,
                                        character: 0,
                                    },
                                    end: Position {
                                        line: body_line.saturating_sub(1) as u32,
                                        character: 100,
                                    },
                                },
                                severity: Some(DiagnosticSeverity::ERROR),
                                source: Some("hurl-xml".to_string()),
                                code: Some(NumberOrString::String("X001".to_string())),
                                message: format!("Invalid XML: {}", e),
                                ..Default::default()
                            });
                        }
                        // TODO: XSD schema validation (requires external library or libxml2 bindings)
                    }

                    // Other body types (multiline string, base64, file, hex) - no validation
                    _ => {}
                }
            }
        }

        diagnostics
    }

    /// Validate XML syntax (well-formedness)
    fn validate_xml_syntax(&self, xml: &str) -> std::result::Result<(), String> {
        validate_xml_syntax(xml)
    }

    // ========================================================================
    // Variable Loading
    // ========================================================================

    fn load_all_variables(&self, root: &Path) -> HashMap<String, VariableInfo> {
        let mut vars: HashMap<String, VariableInfo> = HashMap::new();

        // Helper to add a variable location
        let add_var =
            |vars: &mut HashMap<String, VariableInfo>, name: String, loc: VariableLocation| {
                vars.entry(name)
                    .or_insert_with(VariableInfo::new)
                    .add_source(loc);
            };

        // 0. Load from system environment - only HURL_ prefixed variables
        // Strip the HURL_ prefix so HURL_HOST becomes HOST
        for (key, value) in std::env::vars() {
            if let Some((var_name, value)) = system_variable(&key, value) {
                let loc = VariableLocation {
                    uri: Url::parse("env://system")
                        .unwrap_or_else(|_| Url::parse("file:///").unwrap()),
                    line: 0,
                    column: 0,
                    value,
                    source: VariableSource::System,
                    file_name: "system".to_string(),
                    level: 0,
                };
                add_var(&mut vars, var_name, loc);
            }
        }

        // 1–2. Each level from the workspace down to this project: .env files, the
        // capture cache, then settings. Later levels win, so the nearest one does.
        let levels: Vec<PathBuf> = inherited_levels(root)
            .into_iter()
            .chain(std::iter::once(root.to_path_buf()))
            .collect();
        let hurl_env = std::env::var("HURL_ENV").ok();
        let selected = self
            .active_profiles
            .get(&root_key(root))
            .map(|p| p.value().clone());
        for (i, level) in levels.iter().enumerate() {
            let mut level_vars = HashMap::new();
            self.load_level_into(level, &mut level_vars);
            // Runs read only the project's own captures, of the profile they run with.
            if level == root {
                self.load_captures_into(root, selected.as_deref(), &mut level_vars);
            }
            for (name, info) in level_vars {
                // Lowest first: among equals, the one added last wins.
                for mut loc in info.sources.into_iter().rev() {
                    if let VariableSource::HurlConfigProfile(p) = &loc.source {
                        if selected.as_deref() == Some(p.as_str()) {
                            loc.source = VariableSource::SelectedProfile(p.clone());
                        }
                    }
                    loc.level = if is_inactive_env_file(&loc.file_name, hurl_env.as_deref()) {
                        0
                    } else {
                        i + 1
                    };
                    if levels.len() > 1 {
                        // Say which level it is from: `.env` alone is ambiguous.
                        loc.file_name = level_label(&loc, level);
                    }
                    add_var(&mut vars, name.clone(), loc);
                }
            }
        }

        // 3. Extract from hurl files (captures, [Options] variable:)
        if let Ok(walker) = GlobWalkerBuilder::from_patterns(root, &["**/*.hurl"])
            .max_depth(MAX_SEARCH_DEPTH)
            .build()
        {
            for entry in walker.filter_map(|e| e.ok()) {
                if let Ok(content) = fs::read_to_string(entry.path()) {
                    if let Ok(uri) = Url::from_file_path(entry.path()) {
                        let file_name = entry
                            .path()
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| "file.hurl".to_string());
                        self.extract_hurl_variables_into(&content, &uri, &file_name, &mut vars);
                    }
                }
            }
        }

        vars
    }

    /// The values that runs with `profile` captured (see [`capture_file`]).
    fn load_captures_into(
        &self,
        root: &Path,
        profile: Option<&str>,
        vars: &mut HashMap<String, VariableInfo>,
    ) {
        let path = capture_file(root, profile);
        let (Ok(content), Ok(uri)) = (fs::read_to_string(&path), Url::from_file_path(&path)) else {
            return;
        };
        let name = capture_file_name(profile);
        self.parse_env_content_into(&content, &uri, &name, VariableSource::EnvCache, vars);
    }

    /// Variables of one level's `.hurl/`: env files and settings.
    fn load_level_into(&self, root: &Path, vars: &mut HashMap<String, VariableInfo>) {
        for pattern in ENV_FILE_PATTERNS {
            if let Ok(walker) = GlobWalkerBuilder::from_patterns(root, &[*pattern])
                .max_depth(MAX_SEARCH_DEPTH)
                .build()
            {
                for entry in walker.filter_map(|e| e.ok()) {
                    if let Ok(content) = fs::read_to_string(entry.path()) {
                        if let Ok(uri) = Url::from_file_path(entry.path()) {
                            let file_name = entry
                                .path()
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_else(|| ".env".to_string());
                            if is_capture_file(&file_name) {
                                continue;
                            }
                            self.parse_env_content_into(
                                &content,
                                &uri,
                                &file_name,
                                VariableSource::EnvFile,
                                vars,
                            );
                        }
                    }
                }
            }
        }

        self.load_hurl_config_into(root, vars);
    }

    /// Parse .env content and add to VariableInfo map.
    /// Variable names are normalized to SCREAMING_SNAKE_CASE.
    fn parse_env_content_into(
        &self,
        content: &str,
        uri: &Url,
        file_name: &str,
        source: VariableSource,
        vars: &mut HashMap<String, VariableInfo>,
    ) {
        for (line_num, line) in content.lines().enumerate() {
            let Some((key, value)) = dotenv_pair(line) else {
                continue;
            };
            let loc = VariableLocation {
                uri: uri.clone(),
                line: line_num as u32,
                column: 0,
                value: value.to_string(),
                source: source.clone(),
                file_name: file_name.to_string(),
                level: 0,
            };
            vars.entry(key.to_string())
                .or_insert_with(VariableInfo::new)
                .add_source(loc);
        }
    }

    /// Load variables from .hurl/settings.json into VariableInfo map
    fn load_hurl_config_into(&self, root: &Path, vars: &mut HashMap<String, VariableInfo>) {
        let config_path = root.join(".hurl/settings.json");
        if !config_path.exists() {
            return;
        }

        let content = match fs::read_to_string(&config_path) {
            Ok(c) => c,
            Err(_) => return,
        };

        let config: HurlConfig = match jsonc::parse(&content)
            .and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
        {
            Ok(c) => c,
            Err(e) => {
                log(&format!("Failed to parse .hurl/settings.json: {}", e));
                return;
            }
        };

        let config_uri = match Url::from_file_path(&config_path) {
            Ok(u) => u,
            Err(_) => return,
        };

        // Find line numbers for variables in the config file
        let lines: Vec<&str> = content.lines().collect();

        // Load inline variables from [variables] section
        for (key, value) in &config.variables.inline {
            // Skip reserved keys
            if key == "files" || key == "secrets" || key == "secrets_file" || key == "secretsFile" {
                continue;
            }

            let value_str = match value {
                serde_json::Value::String(s) => s.clone(),
                serde_json::Value::Number(n) => n.to_string(),
                serde_json::Value::Bool(b) => b.to_string(),
                _ => continue,
            };

            // Find the line number for this variable
            let mut line_num = 0;
            let search_key = format!("\"{}\"", key);

            for (i, line) in lines.iter().enumerate() {
                if line.contains(&search_key) && line.contains(':') {
                    line_num = i as u32;
                    break;
                }
            }

            let loc = VariableLocation {
                uri: config_uri.clone(),
                line: line_num,
                column: 0,
                value: value_str,
                source: VariableSource::HurlConfig,
                file_name: "settings.json".to_string(),
                level: 0,
            };
            vars.entry(key.clone())
                .or_insert_with(VariableInfo::new)
                .add_source(loc);
        }

        // Load secrets from [variables.secrets] section (masked values)
        for (key, value) in &config.variables.secrets {
            // We only care that the variable name exists for completions/hover/no-undefined-warning.
            // The actual secret value is masked.
            let _value_valid = matches!(
                value,
                serde_json::Value::String(_)
                    | serde_json::Value::Number(_)
                    | serde_json::Value::Bool(_)
            );
            if !_value_valid {
                continue;
            }

            let mut line_num = 0;
            let search_key = format!("\"{}\"", key);
            let mut in_secrets = false;
            for (i, line) in lines.iter().enumerate() {
                if line.contains("\"secrets\"") {
                    in_secrets = true;
                }
                if in_secrets && line.contains(&search_key) && line.contains(':') {
                    line_num = i as u32;
                    break;
                }
            }

            let loc = VariableLocation {
                uri: config_uri.clone(),
                line: line_num,
                column: 0,
                value: "<secret>".to_string(),
                source: VariableSource::HurlConfigSecret,
                file_name: "settings.json".to_string(),
                level: 0,
            };
            vars.entry(key.clone())
                .or_insert_with(VariableInfo::new)
                .add_source(loc);
        }

        // Secrets each user stores outside the repo: only their names are in settings.json.
        for name in &config.variables.required_secrets {
            let search_key = format!("\"{}\"", name);
            let line_num = lines
                .iter()
                .position(|l| l.contains(&search_key))
                .unwrap_or(0) as u32;
            let loc = VariableLocation {
                uri: config_uri.clone(),
                line: line_num,
                column: 0,
                value: "<secret>".to_string(),
                source: VariableSource::HurlConfigSecret,
                file_name: "settings.json".to_string(),
                level: 0,
            };
            vars.entry(name.clone())
                .or_insert_with(VariableInfo::new)
                .add_source(loc);
        }

        // Load secrets from secrets_file (if specified)
        if let Some(ref secrets_file) = config.variables.secrets_file {
            let full_path = if secrets_file.is_absolute() {
                secrets_file.clone()
            } else {
                root.join(secrets_file)
            };

            if let Ok(file_content) = fs::read_to_string(&full_path) {
                if let Ok(file_uri) = Url::from_file_path(&full_path) {
                    let var_file_name = full_path
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| "secrets".to_string());
                    // Parse secrets file as .env format but mask all values
                    for (i, line) in file_content.lines().enumerate() {
                        if let Some((name, _)) = dotenv_pair(line) {
                            let loc = VariableLocation {
                                uri: file_uri.clone(),
                                line: i as u32,
                                column: 0,
                                value: "<secret>".to_string(),
                                source: VariableSource::HurlConfigSecret,
                                file_name: var_file_name.clone(),
                                level: 0,
                            };
                            vars.entry(name.to_string())
                                .or_insert_with(VariableInfo::new)
                                .add_source(loc);
                        }
                    }
                }
            }
        }

        // Load variables from files specified in variables.files = [...]
        for file_path in &config.variables.files {
            let full_path = if file_path.is_absolute() {
                file_path.clone()
            } else {
                root.join(file_path)
            };

            if let Ok(file_content) = fs::read_to_string(&full_path) {
                if let Ok(file_uri) = Url::from_file_path(&full_path) {
                    let var_file_name = full_path
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| "variables".to_string());
                    self.parse_env_content_into(
                        &file_content,
                        &file_uri,
                        &var_file_name,
                        VariableSource::HurlConfigFile,
                        vars,
                    );
                }
            }
        }

        // Store profile names and load profile variables for this workspace
        let profile_names: Vec<String> = config.profiles.keys().cloned().collect();
        if !profile_names.is_empty() {
            log(&format!("Found profiles: {:?}", profile_names));
            self.profiles
                .insert(root.to_string_lossy().to_string(), profile_names);
        }

        // Load variables from all profiles (lower priority than inline vars)
        // This ensures completions/hover/no-undefined-warning work regardless of active profile
        let mut profile_var_count = 0usize;
        for (profile_name, profile_config) in &config.profiles {
            for (key, value) in &profile_config.variables {
                let value_str = match value {
                    serde_json::Value::String(s) => s.clone(),
                    serde_json::Value::Number(n) => n.to_string(),
                    serde_json::Value::Bool(b) => b.to_string(),
                    _ => continue,
                };

                // Find line number for this profile variable
                let mut line_num = 0;
                let search_key = format!("\"{}\"", key);
                let profile_search = format!("\"{}\"", profile_name);
                let mut in_profile = false;
                for (i, line) in lines.iter().enumerate() {
                    if line.contains(&profile_search) {
                        in_profile = true;
                    }
                    if in_profile && line.contains(&search_key) && line.contains(':') {
                        line_num = i as u32;
                        break;
                    }
                }

                let loc = VariableLocation {
                    uri: config_uri.clone(),
                    line: line_num,
                    column: 0,
                    value: value_str,
                    source: VariableSource::HurlConfigProfile(profile_name.clone()),
                    file_name: format!("settings.json [profile: {}]", profile_name),
                    level: 0,
                };
                vars.entry(key.clone())
                    .or_insert_with(VariableInfo::new)
                    .add_source(loc);
                profile_var_count += 1;
            }
        }

        let secret_count = config.variables.secrets.len();
        log(&format!(
            "Loaded {} inline + {} secret + {} profile variables from hurl.config",
            config.variables.inline.len(),
            secret_count,
            profile_var_count,
        ));
    }

    /// Parse TOML config with flattened [variables] section
    /// Extract variables from [Options] and [Captures] sections in .hurl files
    fn extract_hurl_variables_into(
        &self,
        content: &str,
        uri: &Url,
        file_name: &str,
        vars: &mut HashMap<String, VariableInfo>,
    ) {
        let mut in_options = false;
        let mut in_captures = false;

        for (line_num, line) in content.lines().enumerate() {
            let trimmed = line.trim();

            if trimmed == "[Options]" {
                in_options = true;
                in_captures = false;
                continue;
            } else if trimmed == "[Captures]" {
                in_captures = true;
                in_options = false;
                continue;
            } else if trimmed.starts_with('[')
                || HTTP_METHODS.iter().any(|m| trimmed.starts_with(m))
            {
                in_options = false;
                in_captures = false;
                continue;
            }

            if in_options && trimmed.starts_with("variable:") {
                if let Some(var_def) = trimmed.strip_prefix("variable:") {
                    let var_def = var_def.trim();
                    if let Some(eq_pos) = var_def.find('=') {
                        let key = var_def[..eq_pos].trim().to_string();
                        let value = var_def[eq_pos + 1..].trim().to_string();
                        if !key.is_empty() {
                            let loc = VariableLocation {
                                uri: uri.clone(),
                                line: line_num as u32,
                                column: line.find("variable:").unwrap_or(0) as u32,
                                value,
                                source: VariableSource::HurlOption,
                                file_name: file_name.to_string(),
                                level: 0,
                            };
                            vars.entry(key)
                                .or_insert_with(VariableInfo::new)
                                .add_source(loc);
                        }
                    }
                }
            }

            if in_captures && trimmed.contains(':') && !trimmed.starts_with('#') {
                if let Some(colon_pos) = trimmed.find(':') {
                    let var_name = trimmed[..colon_pos].trim();
                    if Self::is_valid_variable_name(var_name) {
                        let loc = VariableLocation {
                            uri: uri.clone(),
                            line: line_num as u32,
                            column: (line.len() - line.trim_start().len()) as u32,
                            value: "<captured>".to_string(),
                            source: VariableSource::HurlCapture,
                            file_name: file_name.to_string(),
                            level: 0,
                        };
                        vars.entry(var_name.to_string())
                            .or_insert_with(VariableInfo::new)
                            .add_source(loc);
                    }
                }
            }
        }
    }

    fn is_valid_variable_name(name: &str) -> bool {
        !name.is_empty()
            && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    }

    /// Generate a detail string for variable completion items
    fn format_var_detail(var_info: &VariableInfo) -> String {
        let var_loc = match var_info.effective() {
            Some(loc) => loc,
            None => return "unknown".to_string(),
        };

        let source = var_loc.source.display();

        if var_loc.value == "<captured>" {
            format!("({}) [{}]", source, var_loc.file_name)
        } else if var_loc.value.len() > 30 {
            let truncated = Self::truncate_str(&var_loc.value, 27);
            format!("{}... ({}) [{}]", truncated, source, var_loc.file_name)
        } else {
            format!("{} ({}) [{}]", var_loc.value, source, var_loc.file_name)
        }
    }

    /// Safely truncate a string to at most `max_chars` characters (not bytes).
    fn truncate_str(s: &str, max_chars: usize) -> &str {
        match s.char_indices().nth(max_chars) {
            Some((idx, _)) => &s[..idx],
            None => s,
        }
    }

    fn get_workspace_root(&self, uri: &Url) -> Option<PathBuf> {
        uri.to_file_path().ok().and_then(|p| {
            p.parent().map(|parent| {
                let mut current = parent.to_path_buf();
                loop {
                    let in_hurl = current.components().any(|c| c.as_os_str() == ".hurl");
                    if !in_hurl && (current.join(".hurl").is_dir() || current.join(".git").exists())
                    {
                        return current;
                    }
                    if !current.pop() {
                        break;
                    }
                }
                parent.to_path_buf()
            })
        })
    }

    /// Field names from the schema of the current request's form or multipart body,
    /// leaving out fields already written.
    /// `[Query]` parameters of the request's operation in the synced API description
    /// (`.hurl/schemas/operations.json`) that the section doesn't have yet.
    fn query_param_completions(
        &self,
        uri: &Url,
        lines: &[&str],
        position: Position,
    ) -> Vec<CompletionItem> {
        let line = position.line as usize;
        let current = lines.get(line).copied().unwrap_or("");
        if current[..byte_col(current, position.character)].contains(':') {
            return Vec::new();
        }
        let Some(root) = self.get_workspace_root(uri) else {
            return Vec::new();
        };
        let (Some(url), Some(method)) = (
            find_current_entry_url(lines, line),
            find_current_entry_method(lines, line),
        ) else {
            return Vec::new();
        };
        let ops = query_params::operations(&root);
        let Some(op) = query_params::match_operation(&ops, &method, &url) else {
            return Vec::new();
        };
        let written = payloads::section_keys(lines, line);
        op.query
            .iter()
            .filter(|p| !written.contains(&p.name))
            .map(|p| CompletionItem {
                label: p.name.clone(),
                kind: Some(CompletionItemKind::FIELD),
                detail: Some(format!("{} ({})", query_params::describe(p), op.id)),
                documentation: p.description.clone().map(Documentation::String),
                insert_text: Some(payloads::form_field_snippet(&p.name, &p.schema, false)),
                insert_text_format: Some(InsertTextFormat::SNIPPET),
                sort_text: Some(format!("0{}{}", if p.required { 0 } else { 1 }, p.name)),
                ..Default::default()
            })
            .collect()
    }

    fn form_field_completions(
        &self,
        uri: &Url,
        lines: &[&str],
        position: Position,
        multipart: bool,
    ) -> Vec<CompletionItem> {
        let line = position.line as usize;
        let current = lines.get(line).copied().unwrap_or("");
        // Only at the start of a field, not in its value.
        if current[..byte_col(current, position.character)].contains(':') {
            return Vec::new();
        }
        let Some(root) = self.get_workspace_root(uri) else {
            return Vec::new();
        };
        let Some(url) = find_current_entry_url(lines, line) else {
            return Vec::new();
        };
        let method = find_current_entry_method(lines, line);
        let media = if multipart {
            "multipart/form-data"
        } else {
            "application/x-www-form-urlencoded"
        };
        let root_key = root.to_string_lossy().to_string();
        let schemas = self
            .schemas
            .entry(root_key)
            .or_insert_with(|| self.load_schemas(&root));
        let Some(schema) = self.find_schema(
            &schemas.request_schemas,
            &url,
            Some(media),
            method.as_deref(),
        ) else {
            return Vec::new();
        };
        let Some(props) = schema
            .schema_json
            .get("properties")
            .and_then(|p| p.as_object())
        else {
            return Vec::new();
        };
        let written = payloads::section_keys(lines, line);
        let required: Vec<&str> = schema
            .schema_json
            .get("required")
            .and_then(|r| r.as_array())
            .map(|r| r.iter().filter_map(|v| v.as_str()).collect())
            .unwrap_or_default();
        let name = payloads::schema_name(&schema.path);
        props
            .iter()
            .filter(|(k, _)| !written.iter().any(|w| w == *k))
            .map(|(k, prop)| {
                let req = required.contains(&k.as_str());
                let file = multipart && payloads::is_file_property(prop);
                CompletionItem {
                    label: k.clone(),
                    kind: Some(CompletionItemKind::FIELD),
                    detail: Some(format!(
                        "{}{} ({name})",
                        if file {
                            "file"
                        } else {
                            prop.get("type").and_then(|t| t.as_str()).unwrap_or("field")
                        },
                        if req { ", required" } else { "" }
                    )),
                    documentation: prop
                        .get("description")
                        .and_then(|d| d.as_str())
                        .map(|d| Documentation::String(d.to_string())),
                    insert_text: Some(payloads::form_field_snippet(k, prop, multipart)),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    // Required fields first.
                    sort_text: Some(format!("0{}{k}", if req { 0 } else { 1 })),
                    ..Default::default()
                }
            })
            .collect()
    }

    /// Where Hurl resolves `file,` paths of the document at `uri`: `files.root` from
    /// .hurl/settings.json, else the document's folder.
    fn file_root_for(&self, uri: &Url) -> Option<PathBuf> {
        let root = self.get_workspace_root(uri)?;
        let path = uri.to_file_path().ok()?;
        Some(payloads::file_root(&root, &path))
    }

    /// Extract file path from a line containing file,path; syntax
    /// Returns (file_path, start_col, end_col) if found at the given position
    fn get_file_path_at_position(line: &str, col: usize) -> Option<(String, usize, usize)> {
        // Look for file,path; pattern
        if let Some(file_start) = line.find("file,") {
            let path_start = file_start + 5; // After "file,"
            if let Some(semicolon) = line[path_start..].find(';') {
                let path_end = path_start + semicolon;
                // Check if cursor is within the path
                if col >= path_start && col <= path_end {
                    let path = line[path_start..path_end].trim().to_string();
                    return Some((path, path_start, path_end));
                }
            }
        }
        None
    }

    /// Get file content preview for hover
    fn get_file_content_preview(
        &self,
        workspace_root: &Path,
        file_path: &str,
        max_lines: usize,
    ) -> Option<String> {
        let full_path = workspace_root.join(file_path);

        if !full_path.exists() {
            return Some(format!("**{}**\n\n_File not found_", file_path));
        }

        // Get file metadata
        let metadata = fs::metadata(&full_path).ok()?;
        let size = metadata.len();
        let size_str = if size < 1024 {
            format!("{} bytes", size)
        } else if size < 1024 * 1024 {
            format!("{:.1} KB", size as f64 / 1024.0)
        } else {
            format!("{:.1} MB", size as f64 / (1024.0 * 1024.0))
        };

        // Try to read as text
        match fs::read_to_string(&full_path) {
            Ok(content) => {
                let lines: Vec<&str> = content.lines().take(max_lines).collect();
                let preview = lines.join("\n");
                let truncated = if content.lines().count() > max_lines {
                    format!("{}\n...", preview)
                } else {
                    preview
                };

                // Detect file type for syntax highlighting
                let ext = full_path.extension().and_then(|e| e.to_str()).unwrap_or("");
                let lang = match ext {
                    "json" => "json",
                    "xml" | "html" => "xml",
                    "yaml" | "yml" => "yaml",
                    "toml" => "toml",
                    "csv" => "csv",
                    _ => "",
                };

                Some(format!(
                    "**{}**\n\n_{}_\n\n```{}\n{}\n```",
                    file_path, size_str, lang, truncated
                ))
            }
            Err(_) => {
                // Binary file
                Some(format!("**{}**\n\n_Binary file ({})_", file_path, size_str))
            }
        }
    }

    /// Hover handler for .env files - shows variable value and usage count
    async fn hover_env_file(&self, uri: &Url, position: Position) -> Result<Option<Hover>> {
        let var_name = match self.get_env_variable_at_position(uri, position).await {
            Some(name) => name,
            None => return Ok(None),
        };

        // Get the value from the file
        let path = match uri.to_file_path() {
            Ok(p) => p,
            Err(_) => return Ok(None),
        };
        let content = match fs::read_to_string(&path) {
            Ok(c) => c,
            Err(_) => return Ok(None),
        };

        let mut value = String::new();
        for line in content.lines() {
            if let Some((key, v)) = dotenv_pair(line) {
                if key == var_name {
                    value = v.to_string();
                    break;
                }
            }
        }

        // Count usages in .hurl files
        let mut usage_count = 0;
        let mut usage_files = Vec::new();
        let pattern = format!("{{{{{}}}}}", var_name);

        if let Some(workspace_root) = self.get_workspace_root(uri) {
            if let Ok(walker) = GlobWalkerBuilder::from_patterns(&workspace_root, &["**/*.hurl"])
                .max_depth(MAX_SEARCH_DEPTH)
                .build()
            {
                for entry in walker.filter_map(|e| e.ok()) {
                    if let Ok(file_content) = fs::read_to_string(entry.path()) {
                        let count = file_content.matches(&pattern).count();
                        if count > 0 {
                            usage_count += count;
                            if let Some(name) = entry.path().file_name().and_then(|n| n.to_str()) {
                                usage_files.push(format!("{} ({})", name, count));
                            }
                        }
                    }
                }
            }
        }

        let usage_text = if usage_count > 0 {
            format!(
                "\n\n**{} usages** in {} files:\n{}",
                usage_count,
                usage_files.len(),
                usage_files
                    .iter()
                    .take(5)
                    .map(|f| format!("- {}", f))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        } else {
            "\n\n_No usages found in .hurl files_".to_string()
        };

        let hover_text = format!("**{}**\n\n```\n{}\n```{}", var_name, value, usage_text);

        Ok(Some(Hover {
            contents: HoverContents::Markup(MarkupContent {
                kind: MarkupKind::Markdown,
                value: hover_text,
            }),
            range: None,
        }))
    }

    /// Get variable name at cursor position in a .env file
    async fn get_env_variable_at_position(&self, uri: &Url, position: Position) -> Option<String> {
        let path = uri.to_file_path().ok()?;
        let content = fs::read_to_string(&path).ok()?;
        let lines: Vec<&str> = content.lines().collect();
        let line = lines.get(position.line as usize)?;

        // .env format: KEY=value, or export KEY=value
        if let Some(eq_pos) = line.find('=') {
            let key = line[..eq_pos].trim();
            let key = key.strip_prefix("export ").map_or(key, str::trim_start);
            // Check if cursor is on the key
            if byte_col(line, position.character) <= eq_pos && !key.is_empty() {
                return Some(key.to_string());
            }
        }
        None
    }

    /// Get variable name at cursor position in hurl.config [variables] section
    async fn get_config_variable_at_position(
        &self,
        uri: &Url,
        position: Position,
    ) -> Option<String> {
        let path = uri.to_file_path().ok()?;
        let content = fs::read_to_string(&path).ok()?;
        let lines: Vec<&str> = content.lines().collect();
        let line = lines.get(position.line as usize)?;
        let trimmed = line.trim();

        // Check if we're in [variables] section
        let mut in_variables = false;
        for i in 0..=position.line as usize {
            let l = lines.get(i).unwrap_or(&"").trim();
            if l.starts_with('[') {
                in_variables = l == "[variables]";
            }
        }

        if !in_variables {
            return None;
        }

        // TOML format: key = "value" or key = value
        if let Some(eq_pos) = trimmed.find('=') {
            let key = trimmed[..eq_pos].trim();
            // Skip reserved keys
            if key != "files" && key != "secrets" && key != "secrets_file" && !key.is_empty() {
                return Some(key.to_string());
            }
        }
        None
    }

    /// Reloads the variables of `level` and of every project below it (they inherit its
    /// values), then checks their open files again, so warnings and hovers follow.
    async fn variables_changed(&self, level: &Path) {
        let mut roots: Vec<PathBuf> = self
            .variables
            .iter()
            .map(|e| PathBuf::from(e.key()))
            .filter(|r| r.starts_with(level))
            .collect();
        if !roots.iter().any(|r| r == level) {
            roots.push(level.to_path_buf());
        }
        for root in &roots {
            self.refresh_variables(root).await;
        }
        // Collect first: no map guard may be held across an await.
        let open: Vec<(Url, String)> = self
            .documents
            .iter()
            .filter_map(|d| {
                let uri = Url::parse(d.key()).ok()?;
                (uri.path().ends_with(".hurl")
                    && self
                        .get_workspace_root(&uri)
                        .is_some_and(|r| roots.contains(&r)))
                .then(|| (uri, d.value().clone()))
            })
            .collect();
        for (uri, content) in open {
            self.publish_diagnostics(&uri, &content).await;
        }
    }

    /// `hurl/activeProfile` notification: the client selected another profile (or none)
    /// for the project at `root`.
    pub async fn active_profile(&self, params: ActiveProfileParams) {
        let root = PathBuf::from(&params.root);
        match params.profile.filter(|p| !p.is_empty()) {
            Some(p) => {
                self.active_profiles.insert(root_key(&root), p);
            }
            None => {
                self.active_profiles.remove(&root_key(&root));
            }
        }
        self.variables_changed(&root).await;
    }

    async fn refresh_variables(&self, workspace_root: &Path) {
        let root_str = workspace_root.to_string_lossy().to_string();
        let vars = self.load_all_variables(workspace_root);
        log(&format!(
            "Loaded {} variables from workspace: {}",
            vars.len(),
            vars.keys().take(10).cloned().collect::<Vec<_>>().join(", ")
        ));
        self.variables.insert(root_str, vars);
    }

    /// JSONPath key completion from the cached last response of the entry at `position`.
    fn cached_jsonpath_completions(
        &self,
        uri: &Url,
        content: &str,
        position: Position,
    ) -> Option<Vec<CompletionItem>> {
        let line = content.lines().nth(position.line as usize)?;
        let before: String = line.chars().take(position.character as usize).collect();
        enum Query<'a> {
            JsonPath(&'a str),
            XPath(&'a str),
            Header(&'a str),
        }
        let query = jsonpath_prefix(&before)
            .map(Query::JsonPath)
            .or_else(|| xpath_prefix(&before).map(Query::XPath))
            .or_else(|| header_prefix(&before).map(Query::Header))?;
        // Inside `xpath "` or `header "` nothing else fits, so say so rather than fall
        // back to keywords; a JSONPath falls back to the generic path completions.
        let fallback = match query {
            Query::JsonPath(_) => None,
            _ => Some(Vec::new()),
        };
        let items = (|| {
            let root = self.get_workspace_root(uri)?;
            // The request is usually being edited while completing, so its cached hash no
            // longer matches: find it by position in the file instead of by line and hash.
            let cache = load_cache(uri, &root)?;
            let index = entry_index_at(content, position.line)?;
            let entry = cache.entries.iter().find(|e| e.index == index)?;
            let response = entry.response.as_ref()?;
            Some(match query {
                Query::JsonPath(typed) => jsonpath_completions(response.body.as_ref()?, typed),
                Query::XPath(typed) => xpath_completions(response.body.as_ref()?.as_str()?, typed),
                Query::Header(typed) => header_completions(&response.headers, typed),
            })
        })();
        match items {
            Some(items) if !items.is_empty() => Some(items),
            _ => match query {
                // Before a run: the shape the API description gives this response.
                Query::JsonPath(typed) => self
                    .schema_jsonpath_completions(uri, content, position, typed)
                    .filter(|items| !items.is_empty())
                    .or(fallback),
                _ => fallback,
            },
        }
    }

    /// JSONPath key completion from the response schema matching the entry at `position`
    /// (by URL, method and the status in its `HTTP` line).
    fn schema_jsonpath_completions(
        &self,
        uri: &Url,
        content: &str,
        position: Position,
        typed: &str,
    ) -> Option<Vec<CompletionItem>> {
        let root = self.get_workspace_root(uri)?;
        let lines: Vec<&str> = content.lines().collect();
        let at = position.line as usize;
        let url = self.find_current_entry_url(&lines, at)?;
        let method = find_current_entry_method(&lines, at);
        let status = lines[..=at.min(lines.len().saturating_sub(1))]
            .iter()
            .rev()
            .take_while(|l| !is_http_method_line(l.trim_start()))
            .find_map(|l| {
                let rest = l.trim_start().strip_prefix("HTTP")?;
                let rest =
                    rest.trim_start_matches(|c: char| c == '/' || c == '.' || c.is_ascii_digit());
                rest.split_whitespace().next().map(str::to_string)
            });
        let root_key = root.to_string_lossy().to_string();
        let schemas = self
            .schemas
            .entry(root_key)
            .or_insert_with(|| self.load_schemas(&root));
        let candidates: Vec<&(SchemaMapping, LoadedSchema)> = schemas
            .response_schemas
            .iter()
            .filter(|(_, s)| {
                match (
                    &status,
                    s.schema_json.get("x-status").and_then(|v| v.as_str()),
                ) {
                    (Some(want), Some(have)) => want == have || want == "*",
                    _ => true,
                }
            })
            .collect();
        let schema = candidates.iter().find_map(|pair| {
            self.find_schema(
                std::slice::from_ref(*pair),
                &url,
                Some("application/json"),
                method.as_deref(),
            )
        })?;
        let skeleton = schema_skeleton(&schema.schema_json, &schema.schema_json, 0);
        let mut items = jsonpath_completions(&skeleton, typed);
        for item in &mut items {
            item.documentation = Some(Documentation::String(format!(
                "From the response schema {}",
                schema
                    .path
                    .file_name()
                    .map(|f| f.to_string_lossy().to_string())
                    .unwrap_or_default()
            )));
        }
        Some(items)
    }

    async fn get_variables(&self, uri: &Url) -> HashMap<String, VariableInfo> {
        let workspace_root = match self.get_workspace_root(uri) {
            Some(root) => root,
            None => return HashMap::new(),
        };

        let root_str = workspace_root.to_string_lossy().to_string();

        if let Some(vars) = self.variables.get(&root_str) {
            return vars.clone();
        }

        self.refresh_variables(&workspace_root).await;
        self.variables
            .get(&root_str)
            .map(|v| v.clone())
            .unwrap_or_default()
    }

    // ========================================================================
    // Diagnostics
    // ========================================================================

    /// Get diagnostics for .env files
    fn get_env_diagnostics(&self, _content: &str) -> Vec<Diagnostic> {
        // No diagnostics for .env files currently
        Vec::new()
    }

    async fn publish_diagnostics(&self, uri: &Url, content: &str) {
        let diagnostics = self.get_diagnostics(uri, content).await;
        self.client
            .publish_diagnostics(uri.clone(), diagnostics, None)
            .await;
    }

    async fn get_diagnostics(&self, uri: &Url, content: &str) -> Vec<Diagnostic> {
        let path = uri.path();

        // Handle .env files
        if path.ends_with(".env") || path.contains(".env.") {
            return self.get_env_diagnostics(content);
        }

        if settings_file::is_settings(path) {
            return uri
                .to_file_path()
                .map(|file| settings_file::diagnostics(&file, content))
                .unwrap_or_default();
        }

        // Only run Hurl diagnostics on .hurl files
        if !path.ends_with(".hurl") {
            return Vec::new();
        }

        let mut diagnostics = Vec::new();
        let lines: Vec<&str> = content.lines().collect();

        // Get variables for this workspace
        let workspace_vars = self.get_variables(uri).await;

        // Variables that the file's hook scripts set.
        let mut hook_variables = std::collections::HashSet::new();

        // Load assertion results from cache
        if let Some(workspace_root) = self.get_workspace_root(uri) {
            hook_variables = script_hooks::set_variables(
                content,
                &workspace_root.join(script_hooks::SCRIPTS_DIR),
            );
            // A helper file called with `hurl.run(file, { vars })` gets its inputs from the caller.
            if let Ok(path) = uri.to_file_path() {
                hook_variables.extend(script_hooks::caller_variables(&path, &workspace_root));
            }
            if self
                .cache_diagnostics
                .load(std::sync::atomic::Ordering::Relaxed)
            {
                diagnostics.extend(self.get_assertion_diagnostics(uri, &workspace_root));
            }
            diagnostics.extend(script_hooks::diagnostics(
                content,
                &workspace_root.join(script_hooks::SCRIPTS_DIR),
            ));
        }

        // Use hurl_core parser for syntax errors
        match parser::parse_hurl_file(content) {
            Ok(hurl_file) => {
                // File parsed successfully - run linting
                // An unsaved file has no folder to look in: it is linted like a project's.
                let in_project = uri.to_file_path().map_or(true, |p| {
                    p.ancestors().skip(1).any(|d| d.join(".hurl").is_dir())
                });
                diagnostics.extend(self.lint_hurl_file(
                    &hurl_file,
                    &lines,
                    &workspace_vars,
                    &hook_variables,
                    in_project,
                    || match (uri.to_file_path(), self.get_workspace_root(uri)) {
                        (Ok(path), Some(root)) => script_hooks::set_in_other_files(&path, &root),
                        _ => Default::default(),
                    },
                ));

                // Older keywords Hurl still accepts: shown struck through, with the new name.
                for (line, start, end, old, new, what) in spec::deprecated_keywords(&hurl_file) {
                    let text = lines.get(line - 1).copied().unwrap_or("");
                    let at = |c: usize| {
                        let byte = text
                            .char_indices()
                            .nth(c - 1)
                            .map_or(text.len(), |(i, _)| i);
                        utf16_col(text, byte)
                    };
                    diagnostics.push(Diagnostic {
                        range: Range {
                            start: Position {
                                line: line as u32 - 1,
                                character: at(start),
                            },
                            end: Position {
                                line: line as u32 - 1,
                                character: at(end),
                            },
                        },
                        severity: Some(DiagnosticSeverity::HINT),
                        tags: Some(vec![DiagnosticTag::DEPRECATED]),
                        source: Some("hurl-lsp".to_string()),
                        message: format!("`{old}` is an older name of the `{new}` {what}."),
                        data: Some(serde_json::json!({ "replace": new })),
                        ..Default::default()
                    });
                }

                // Validate JSON bodies against schemas
                if let Some(workspace_root) = self.get_workspace_root(uri) {
                    diagnostics.extend(self.validate_bodies(&hurl_file, &workspace_root, &lines));
                }
                // `file,` references Hurl could not read.
                if let Some(file_root) = self.file_root_for(uri) {
                    diagnostics.extend(payloads::file_diagnostics(&hurl_file, &file_root));
                }
            }
            Err(e) => {
                let pos = e.pos;
                let line_idx = pos.line.saturating_sub(1);
                let col_idx = pos.column.saturating_sub(1);

                // Get the actual line content for context
                let line_content = lines.get(line_idx).copied().unwrap_or("");
                let line_preview = if line_content.len() > 60 {
                    format!("{}...", Self::truncate_str(line_content, 60))
                } else {
                    line_content.to_string()
                };

                // Calculate error span. Hurl counts columns in chars: slice by bytes and
                // answer in UTF-16 units.
                let byte_idx = line_content
                    .char_indices()
                    .nth(col_idx)
                    .map_or(line_content.len(), |(i, _)| i);
                let error_len = self.get_error_span_length(&e.kind, line_content, byte_idx);

                let range = Range {
                    start: Position {
                        line: line_idx as u32,
                        character: utf16_col(line_content, byte_idx),
                    },
                    end: Position {
                        line: line_idx as u32,
                        character: utf16_col(line_content, byte_idx + error_len),
                    },
                };

                // Generate detailed error message
                let (message, suggestion) = self.format_parse_error(&e.kind, line_content, col_idx);

                let full_message = if suggestion.is_empty() {
                    format!(
                        "{}\n\nLine {}: `{}`\n       {}^",
                        message,
                        pos.line,
                        line_preview,
                        " ".repeat(col_idx.min(line_preview.len()))
                    )
                } else {
                    format!(
                        "{}\n\nLine {}: `{}`\n       {}^\n\nSuggestion: {}",
                        message,
                        pos.line,
                        line_preview,
                        " ".repeat(col_idx.min(line_preview.len())),
                        suggestion
                    )
                };

                diagnostics.push(Diagnostic {
                    range,
                    severity: Some(DiagnosticSeverity::ERROR),
                    source: Some("hurl-lsp".to_string()),
                    code: Some(NumberOrString::String(self.get_error_code(&e.kind))),
                    message: full_message,
                    ..Default::default()
                });
            }
        }

        // Run additional lint checks that don't require a parsed AST
        diagnostics.extend(self.lint_raw_content(&lines));

        diagnostics
    }

    /// Get the length of the error span for highlighting
    fn get_error_span_length(
        &self,
        kind: &parser::ParseErrorKind,
        line: &str,
        col: usize,
    ) -> usize {
        use parser::ParseErrorKind::*;
        match kind {
            Method { name } => name.len().max(1),
            Expecting { value } => value.len().max(1),
            InvalidOption(opt) => opt.len().max(1),
            InvalidDurationUnit(unit) => unit.len().max(1),
            RequestSectionName { name } | ResponseSectionName { name } => name.len() + 2, // Include []
            Variable(var) => var.len() + 4, // Include {{ }}
            UrlIllegalCharacter(_) => 1,
            _ => {
                // Try to find word boundary
                let remaining = line.get(col.min(line.len())..).unwrap_or("");
                remaining
                    .find(|c: char| c.is_whitespace() || c == ']' || c == '}')
                    .unwrap_or(remaining.len())
                    .max(1)
            }
        }
    }

    /// Get error code for the diagnostic
    fn get_error_code(&self, kind: &parser::ParseErrorKind) -> String {
        use parser::ParseErrorKind::*;
        match kind {
            DuplicateSection => "E001",
            EscapeChar => "E002",
            Expecting { .. } => "E003",
            FileContentType => "E004",
            Filename => "E005",
            GraphQlVariables => "E006",
            HexDigit => "E007",
            InvalidCookieAttribute => "E008",
            InvalidDurationUnit(_) => "E009",
            InvalidOption(_) => "E010",
            Json(_) => "E011",
            JsonPathExpr => "E012",
            Method { .. } => "E013",
            Multiline => "E014",
            MultilineLanguageHint(_) => "E015",
            OddNumberOfHexDigits => "E016",
            Predicate => "E017",
            PredicateValue => "E018",
            RegexExpr { .. } => "E019",
            RequestSection => "E020",
            RequestSectionName { .. } => "E021",
            ResponseSection => "E022",
            ResponseSectionName { .. } => "E023",
            Space => "E024",
            Status => "E025",
            TemplateVariable => "E026",
            Unicode => "E027",
            UrlIllegalCharacter(_) => "E028",
            UrlInvalidStart => "E029",
            Variable(_) => "E030",
            Version => "E031",
            XPathExpr => "E032",
            Xml => "E033",
        }
        .to_string()
    }

    /// Format a parse error into a human-readable message with suggestion
    fn format_parse_error(
        &self,
        kind: &parser::ParseErrorKind,
        _line: &str,
        _col: usize,
    ) -> (String, String) {
        use parser::ParseErrorKind::*;

        match kind {
            DuplicateSection => (
                "Duplicate section found. Each section type can only appear once per request/response.".to_string(),
                "Remove the duplicate section or merge its contents with the existing one.".to_string()
            ),

            EscapeChar => (
                "Invalid escape character. Valid escape sequences are: \\n, \\r, \\t, \\\\, \\\", \\u{XXXX}".to_string(),
                "Use a valid escape sequence or remove the backslash.".to_string()
            ),

            Expecting { value } => {
                let suggestion = match value.as_str() {
                    ":" => "Add a colon after the header name, e.g., `Content-Type: application/json`",
                    "}" => "Close the template variable with `}}`",
                    "{" => "Open the template variable with `{{`",
                    "]" => "Close the section with `]`",
                    "[" => "Open a section with `[`, e.g., `[Query]`, `[Asserts]`",
                    "\"" => "Close the string with a double quote",
                    _ => ""
                };
                (
                    format!("Expected `{}` at this position.", value),
                    suggestion.to_string()
                )
            },

            FileContentType => (
                "Invalid file content type. Expected a valid MIME type.".to_string(),
                "Use a valid content type like `text/plain`, `application/octet-stream`, etc.".to_string()
            ),

            Filename => (
                "Invalid filename. The filename cannot be empty or contain invalid characters.".to_string(),
                "Provide a valid filename for the file reference.".to_string()
            ),

            GraphQlVariables => (
                "Invalid GraphQL variables. Variables must be valid JSON object.".to_string(),
                "Ensure the variables section contains valid JSON, e.g., `variables { \"id\": 1 }`".to_string()
            ),

            HexDigit => (
                "Invalid hexadecimal digit. Expected 0-9, a-f, or A-F.".to_string(),
                "Use valid hex characters: 0123456789abcdefABCDEF".to_string()
            ),

            InvalidCookieAttribute => {
                let valid_attrs = "[Value], [Expires], [Max-Age], [Domain], [Path], [Secure], [HttpOnly], [SameSite]";
                (
                    format!("Invalid cookie attribute. Valid attributes are: {}", valid_attrs),
                    "Use one of the valid cookie attributes.".to_string()
                )
            },

            InvalidDurationUnit(unit) => (
                format!("Invalid duration unit `{}`. Valid units are: ms (milliseconds), s (seconds), m (minutes).", unit),
                "Use a valid duration unit, e.g., `delay: 500ms`, `max-time: 30s`".to_string()
            ),

            InvalidOption(opt) => {
                let valid_options = "aws-sigv4, cacert, cert, compressed, connect-timeout, delay, \
                    http1.0, http1.1, http2, http3, insecure, ipv4, ipv6, location, \
                    max-redirs, max-time, output, proxy, repeat, retry, retry-interval, \
                    skip, unix-socket, user, variable, verbose, very-verbose";
                (
                    format!("Unknown option `{}`. This is not a valid Hurl option.", opt),
                    format!("Valid options include: {}", valid_options)
                )
            },

            Json(variant) => {
                let (msg, sug) = match variant {
                    parser::JsonErrorVariant::MaxDepthExceeded { max_depth } => {
                        return (
                            format!("JSON body is nested deeper than the maximum of {max_depth} levels."),
                            "Flatten the structure or move it to a file body.".to_string(),
                        );
                    }
                    parser::JsonErrorVariant::TrailingComma => (
                        "Trailing comma in JSON is not allowed.",
                        "Remove the trailing comma before the closing brace/bracket."
                    ),
                    parser::JsonErrorVariant::ExpectingElement => (
                        "Expected a JSON value (string, number, boolean, null, array, or object).",
                        "Add a valid JSON value."
                    ),
                    parser::JsonErrorVariant::EmptyElement => (
                        "Empty element in JSON array or object.",
                        "Add a value or remove the extra comma."
                    ),
                };
                (msg.to_string(), sug.to_string())
            },

            JsonPathExpr => (
                "Invalid JSONPath expression. JSONPath must start with `$` and use valid syntax.".to_string(),
                "Example: `jsonpath \"$.store.book[0].title\"` or `jsonpath \"$.users[*].name\"`".to_string()
            ),

            Method { name } => {
                let valid_methods = HTTP_METHODS.join(", ");
                (
                    format!("Unknown HTTP method `{}`. ", name),
                    format!("Valid methods are: {}", valid_methods)
                )
            },

            Multiline => (
                "Invalid multiline string. Multiline strings must be enclosed in triple backticks.".to_string(),
                "Use ``` to start and end multiline strings. Optional type hint: ```json, ```xml, ```graphql".to_string()
            ),

            MultilineLanguageHint(attr) => (
                format!("Invalid multiline language hint `{}`. Valid hints are: json, xml, graphql, raw.", attr),
                "Use a valid multiline type or remove the attribute.".to_string()
            ),

            OddNumberOfHexDigits => (
                "Hex byte array must have an even number of digits (each byte is 2 hex digits).".to_string(),
                "Add or remove a hex digit to make the count even.".to_string()
            ),

            Predicate => {
                let predicates = "==, !=, >, >=, <, <=, contains, startsWith, endsWith, matches, \
                    exists, isBoolean, isCollection, isDate, isEmpty, isFloat, isInteger, \
                    isIsoDate, isList, isNumber, isObject, isString, isUuid, isIpv4, isIpv6, includes";
                (
                    "Invalid predicate. Could not parse the assertion predicate.".to_string(),
                    format!("Valid predicates: {}. Use `not` prefix for negation.", predicates)
                )
            },

            PredicateValue => (
                "Invalid predicate value. The value after the predicate is not valid.".to_string(),
                "Ensure the value matches the expected type (string, number, boolean, etc.)".to_string()
            ),

            RegexExpr { message } => (
                format!("Invalid regular expression: {}", message),
                "Check your regex syntax. Hurl uses Rust regex syntax.".to_string()
            ),

            RequestSection => (
                "Invalid request section. Expected a valid section or request body.".to_string(),
                "Valid request sections: [Query], [Form], [Multipart], [Cookies], [BasicAuth], [Options]".to_string()
            ),

            RequestSectionName { name } => (
                format!("Unknown request section `[{}]`.", name),
                "Valid request sections: [Query], [QueryStringParams], [Form], [FormParams], \
                    [Multipart], [MultipartFormData], [Cookies], [BasicAuth], [Options]".to_string()
            ),

            ResponseSection => (
                "Invalid response section. Expected [Captures] or [Asserts].".to_string(),
                "Valid response sections: [Captures], [Asserts]".to_string()
            ),

            ResponseSectionName { name } => (
                format!("Unknown response section `[{}]`.", name),
                "Valid response sections: [Captures], [Asserts]".to_string()
            ),

            Space => (
                "Expected whitespace (space or tab) at this position.".to_string(),
                "Add a space between elements.".to_string()
            ),

            Status => (
                "Invalid HTTP status code. Expected a number between 100-599 or `*` for any status.".to_string(),
                "Use a valid status code like 200, 404, 500, or `*` to match any status.".to_string()
            ),

            TemplateVariable => (
                "Invalid template variable syntax.".to_string(),
                "Use `{{variable_name}}` or `{{variable_name | filter}}`. Built-in: `{{newUuid}}`, `{{newDate}}`".to_string()
            ),

            Unicode => (
                "Invalid Unicode escape sequence. Expected \\u{XXXX} format with 1-6 hex digits.".to_string(),
                "Use format: \\u{1F600} for emoji or \\u{00E9} for 'é'".to_string()
            ),

            UrlIllegalCharacter(c) => (
                format!("Illegal character `{}` in URL. This character must be percent-encoded.", c),
                format!("Replace `{}` with `%{:02X}` or use a template variable.", c, *c as u8)
            ),

            UrlInvalidStart => (
                "Invalid URL. URLs must start with a scheme (http://, https://) or a template variable.".to_string(),
                "Example: `https://example.com` or `{{baseurl}}/api/users`".to_string()
            ),

            Variable(var) => (
                format!("Invalid variable name `{}`. Variable names must be alphanumeric with underscores.", var),
                "Use valid characters: a-z, A-Z, 0-9, _ (cannot start with a number)".to_string()
            ),

            Version => (
                "Invalid HTTP version. Expected HTTP, HTTP/1.0, HTTP/1.1, HTTP/2, or HTTP/3.".to_string(),
                "Use a valid HTTP version followed by a status code, e.g., `HTTP/1.1 200`".to_string()
            ),

            XPathExpr => (
                "Invalid XPath expression.".to_string(),
                "Example: `xpath \"//div[@class='content']\"` or `xpath \"string(/html/head/title)\"`".to_string()
            ),

            Xml => (
                "Invalid XML content.".to_string(),
                "Ensure the XML is well-formed with proper opening/closing tags.".to_string()
            ),
        }
    }

    // ========================================================================
    // Assertion Cache
    // ========================================================================

    /// Reads assertion results from .hurl.cache and generates diagnostics.
    fn get_assertion_diagnostics(&self, uri: &Url, workspace_root: &Path) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();

        let cache = match load_valid_cache(uri, workspace_root) {
            Some(c) => c,
            None => return diagnostics,
        };

        for entry in &cache.entries {
            for assert in &entry.asserts {
                if !assert.success {
                    let line = assert.line.saturating_sub(1); // Convert to 0-indexed
                    let message = assert.message.as_deref().unwrap_or("Assertion failed");
                    diagnostics.push(Diagnostic {
                        range: Range {
                            start: Position { line, character: 0 },
                            end: Position {
                                line,
                                character: 100,
                            },
                        },
                        severity: Some(DiagnosticSeverity::ERROR),
                        code: Some(NumberOrString::String("hurl-assert-fail".to_string())),
                        source: Some("hurl".to_string()),
                        message: format!("✗ {}", message),
                        related_information: None,
                        tags: None,
                        code_description: None,
                        data: None,
                    });
                }
            }
        }

        // A run's summary is not a problem: the client shows it in its status bar and log.

        diagnostics
    }

    /// Lint a successfully parsed Hurl file
    fn lint_hurl_file(
        &self,
        hurl_file: &hurl_core::ast::HurlFile,
        lines: &[&str],
        workspace_vars: &HashMap<String, VariableInfo>,
        hook_variables: &std::collections::HashSet<String>,
        in_project: bool,
        set_in_other_files: impl FnOnce() -> std::collections::HashSet<String>,
    ) -> Vec<Diagnostic> {
        // Read only when a variable has no value here.
        let elsewhere = once_cell::unsync::Lazy::new(set_in_other_files);
        let mut diagnostics = Vec::new();
        let mut defined_variables: std::collections::HashSet<String> =
            std::collections::HashSet::new();
        let mut used_variables: std::collections::HashSet<String> =
            std::collections::HashSet::new();

        // 1. Variables Hurl reads from the environment: HURL_VARIABLE_<name> and
        //    HURL_SECRET_<name>. (Other HURL_* names are options, like HURL_INSECURE.)
        for (key, _) in std::env::vars() {
            if let Some(var_name) = key
                .strip_prefix("HURL_VARIABLE_")
                .or_else(|| key.strip_prefix("HURL_SECRET_"))
            {
                defined_variables.insert(var_name.to_string());
            }
        }

        // 2. Collect variables from .env files (higher priority - overwrites system)
        for var_name in workspace_vars.keys() {
            defined_variables.insert(var_name.clone());
        }

        // 3. Variables set by the file's script hooks (`vars.set("name", ...)`).
        defined_variables.extend(hook_variables.iter().cloned());

        for (entry_idx, entry) in hurl_file.entries.iter().enumerate() {
            let request = &entry.request;

            // Get entry line number from request source info
            let entry_line = request.source_info.start.line.saturating_sub(1) as u32;

            // Check for missing URL
            if request.url.to_string().trim().is_empty() {
                diagnostics.push(Diagnostic {
                    range: Range {
                        start: Position {
                            line: entry_line,
                            character: 0,
                        },
                        end: Position {
                            line: entry_line,
                            character: 10,
                        },
                    },
                    severity: Some(DiagnosticSeverity::ERROR),
                    source: Some("hurl-lsp".to_string()),
                    code: Some(NumberOrString::String("L001".to_string())),
                    message: "Request is missing a URL.".to_string(),
                    ..Default::default()
                });
            }

            // `[Options] variable: name=value` defines `name` for this and later requests.
            for option in request.options() {
                if let hurl_core::ast::OptionKind::Variable(def) = &option.kind {
                    defined_variables.insert(def.name.clone());
                }
            }

            // Collect captured variables
            if let Some(response) = &entry.response {
                for capture in response.captures() {
                    defined_variables.insert(capture.name.to_string());
                }

                // Hint when nothing checks the response: no asserts, any status (`HTTP *`)
                // and no `# @after` script (whose `test()` calls are checks). `HTTP 200`
                // is itself an assertion, so it gets no hint.
                let any_status = matches!(response.status.value, hurl_core::ast::StatusValue::Any);
                let after_hook = hook_comment_above(lines, entry_line as usize, "after");
                if response.asserts().is_empty()
                    && any_status
                    && !after_hook
                    && entry_idx < hurl_file.entries.len() - 1
                {
                    let response_line = response.source_info.start.line.saturating_sub(1) as u32;
                    diagnostics.push(Diagnostic {
                        range: Range {
                            start: Position { line: response_line, character: 0 },
                            end: Position { line: response_line, character: 10 },
                        },
                        severity: Some(DiagnosticSeverity::HINT),
                        source: Some("hurl-lsp".to_string()),
                        code: Some(NumberOrString::String("L002".to_string())),
                        message: "Response has no assertions. Consider adding [Asserts] to validate the response.".to_string(),
                        ..Default::default()
                    });
                }
            } else if entry_idx < hurl_file.entries.len() - 1 {
                // No response section at all (except for last entry)
                diagnostics.push(Diagnostic {
                    range: Range {
                        start: Position { line: entry_line, character: 0 },
                        end: Position { line: entry_line, character: 10 },
                    },
                    severity: Some(DiagnosticSeverity::HINT),
                    source: Some("hurl-lsp".to_string()),
                    code: Some(NumberOrString::String("L003".to_string())),
                    message: format!("Entry {} has no response section. The response status will not be validated.", entry_idx + 1),
                    ..Default::default()
                });
            }
        }

        // Check for undefined variables (scan raw content for {{var}}), each name once: a
        // file that uses `{{host}}` in fifty requests has one thing to fix. Files without a
        // Hurl project get their values on the command line, which can't be seen from here,
        // so there it is only a note.
        let mut noted = std::collections::HashSet::new();
        for (line_num, line) in lines.iter().enumerate() {
            for cap in VAR_REGEX.captures_iter(line) {
                let var_name = &cap[1];
                used_variables.insert(var_name.to_string());

                // Skip built-in functions
                if var_name == "newUuid" || var_name == "newDate" || var_name == "getEnv" {
                    continue;
                }

                if !defined_variables.contains(var_name)
                    && !elsewhere.contains(var_name)
                    && noted.insert(var_name.to_string())
                {
                    let col = cap.get(0).map(|m| m.start()).unwrap_or(0);
                    diagnostics.push(Diagnostic {
                        range: Range {
                            start: Position {
                                line: line_num as u32,
                                character: col as u32,
                            },
                            end: Position {
                                line: line_num as u32,
                                character: (col + var_name.len() + 4) as u32,
                            },
                        },
                        severity: Some(if in_project {
                            DiagnosticSeverity::WARNING
                        } else {
                            DiagnosticSeverity::INFORMATION
                        }),
                        source: Some("hurl-lsp".to_string()),
                        code: Some(NumberOrString::String("L004".to_string())),
                        message: if in_project {
                            format!(
                                "Variable `{}` is used but not defined.\n\n\
                            Define it in:\n\
                            - .env file: `{}=value`\n\
                            - Command line: `--variable {}=value`\n\
                            - [Captures] section: `{}: jsonpath \"$.field\"`",
                                var_name, var_name, var_name, var_name
                            )
                        } else {
                            format!(
                            "Variable `{var_name}` is used but not defined in this file.\n\n\
                            If you pass it with `--variable` or a variables file, create a Hurl \
                            project here (`hurl-tools init`): it finds the values your scripts use."
                        )
                        },
                        ..Default::default()
                    });
                }
            }
        }

        diagnostics.extend(inline_query_diagnostics(lines, workspace_vars));
        diagnostics
    }

    /// Lint raw content for issues that don't require parsing
    fn lint_raw_content(&self, lines: &[&str]) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();

        for (line_num, line) in lines.iter().enumerate() {
            let trimmed = line.trim();

            // Check for tabs in indentation (style warning)
            if line.starts_with('\t') {
                diagnostics.push(Diagnostic {
                    range: Range {
                        start: Position {
                            line: line_num as u32,
                            character: 0,
                        },
                        end: Position {
                            line: line_num as u32,
                            character: 1,
                        },
                    },
                    severity: Some(DiagnosticSeverity::HINT),
                    source: Some("hurl-lsp".to_string()),
                    code: Some(NumberOrString::String("S001".to_string())),
                    message: "Consider using spaces instead of tabs for consistent formatting."
                        .to_string(),
                    ..Default::default()
                });
            }

            // Check for trailing whitespace
            if line.len() > trimmed.len() && line.ends_with(' ') {
                let trailing_start = line.trim_end().len();
                diagnostics.push(Diagnostic {
                    range: Range {
                        start: Position {
                            line: line_num as u32,
                            character: trailing_start as u32,
                        },
                        end: Position {
                            line: line_num as u32,
                            character: line.len() as u32,
                        },
                    },
                    severity: Some(DiagnosticSeverity::HINT),
                    source: Some("hurl-lsp".to_string()),
                    code: Some(NumberOrString::String("S002".to_string())),
                    message: "Trailing whitespace.".to_string(),
                    ..Default::default()
                });
            }

            // Check for common typos in sections
            let section_typos: &[(&str, &str)] = &[
                ("[Asserts]", "[Assert]"),
                ("[Asserts]", "[asserts]"),
                ("[Captures]", "[Capture]"),
                ("[Captures]", "[captures]"),
                ("[Options]", "[options]"),
                ("[Query]", "[query]"),
                ("[BasicAuth]", "[Basic Auth]"),
                ("[BasicAuth]", "[Auth]"),
            ];

            for (correct, typo) in section_typos {
                if trimmed == *typo {
                    diagnostics.push(Diagnostic {
                        range: Range {
                            start: Position {
                                line: line_num as u32,
                                character: 0,
                            },
                            end: Position {
                                line: line_num as u32,
                                character: line.len() as u32,
                            },
                        },
                        severity: Some(DiagnosticSeverity::ERROR),
                        source: Some("hurl-lsp".to_string()),
                        code: Some(NumberOrString::String("L005".to_string())),
                        message: format!(
                            "Did you mean `{}`? Section names are case-sensitive.",
                            correct
                        ),
                        ..Default::default()
                    });
                }
            }

            // Check for deprecated header syntax (no space after colon)
            if trimmed.contains(':') && !trimmed.starts_with('#') && !trimmed.starts_with('[') {
                if let Some(colon_pos) = trimmed.find(':') {
                    let after_colon = &trimmed[colon_pos + 1..];
                    if !after_colon.is_empty()
                        && !after_colon.starts_with(' ')
                        && !after_colon.starts_with('\t')
                    {
                        // Check if this looks like a header (not a URL or other content)
                        let before_colon = &trimmed[..colon_pos];
                        // A header name is one token: `GET http://host:8080` and
                        // `"key":1` are not headers.
                        let is_header_name = !before_colon.is_empty()
                            && before_colon
                                .bytes()
                                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_');
                        if is_header_name && !after_colon.starts_with("//") {
                            let line_offset = line.find(trimmed).unwrap_or(0);
                            diagnostics.push(Diagnostic {
                                range: Range {
                                    start: Position {
                                        line: line_num as u32,
                                        character: (line_offset + colon_pos + 1) as u32,
                                    },
                                    end: Position {
                                        line: line_num as u32,
                                        character: (line_offset + colon_pos + 2) as u32,
                                    },
                                },
                                severity: Some(DiagnosticSeverity::HINT),
                                source: Some("hurl-lsp".to_string()),
                                code: Some(NumberOrString::String("S003".to_string())),
                                message: "Consider adding a space after the colon for readability."
                                    .to_string(),
                                ..Default::default()
                            });
                        }
                    }
                }
            }
        }

        diagnostics
    }

    // ========================================================================
    // Document Symbols
    // ========================================================================

    fn get_document_symbols(&self, content: &str) -> Vec<DocumentSymbol> {
        document_symbols(content)
    }

    // ========================================================================
    // Formatting
    // ========================================================================

    fn format_document(&self, content: &str) -> Option<Vec<TextEdit>> {
        let formatted = format_hurl(content)?;
        if formatted == content {
            return None;
        }
        let line_count = content.lines().count();
        Some(vec![TextEdit {
            range: Range {
                start: Position {
                    line: 0,
                    character: 0,
                },
                end: Position {
                    line: line_count as u32,
                    character: 0,
                },
            },
            new_text: formatted,
        }])
    }

    // ========================================================================
    // Completion Helpers
    // ========================================================================

    fn get_completion_context(&self, content: &str, position: Position) -> CompletionContext {
        get_completion_context(content, position)
    }

    /// Check if cursor is inside a JSON object body (not array, not a variable `{{`)
    fn is_in_json_body(&self, lines: &[&str], current_line: usize) -> bool {
        is_in_json_body(lines, current_line)
    }

    /// Find JSON property keys already defined in the current body
    /// Scans backward from cursor to the opening `{` to find `"key":` patterns
    fn find_defined_json_keys(&self, lines: &[&str], current_line: usize) -> Vec<String> {
        find_defined_json_keys(lines, current_line)
    }

    /// Find the URL of the current HTTP entry based on cursor position
    /// Looks backward from cursor to find the most recent HTTP method line
    fn find_current_entry_url(&self, lines: &[&str], current_line: usize) -> Option<String> {
        find_current_entry_url(lines, current_line)
    }

    /// Find the line number of a property definition in a schema file.
    /// Searches for `"propertyName"` within a `"properties"` block first,
    /// then falls back to finding it anywhere in the file.
    /// Returns a 0-indexed line number.
    fn find_property_line_in_schema(schema_path: &Path, property_name: &str) -> Option<u32> {
        let content = fs::read_to_string(schema_path).ok()?;
        let target = format!("\"{}\"", property_name);
        let mut in_properties = false;

        // First pass: find within "properties" block
        for (i, line) in content.lines().enumerate() {
            let trimmed = line.trim();
            if trimmed.contains("\"properties\"") && trimmed.contains('{') {
                in_properties = true;
                continue;
            }
            if trimmed == "\"properties\": {" || trimmed == "\"properties\":{" {
                in_properties = true;
                continue;
            }
            // Also handle "properties" on one line and { on the next
            if trimmed == "\"properties\":" {
                in_properties = true;
                continue;
            }
            if in_properties && trimmed.contains(&target) {
                return Some(i as u32);
            }
        }

        // Fallback: find anywhere in the file
        for (i, line) in content.lines().enumerate() {
            if line.contains(&target) {
                return Some(i as u32);
            }
        }

        None
    }

    fn get_variable_at_position(&self, content: &str, position: Position) -> Option<String> {
        let lines: Vec<&str> = content.lines().collect();
        let line = lines.get(position.line as usize)?;
        let col = byte_col(line, position.character);

        // First, check if we're in a {{var}} reference
        let before = &line[..col];
        if let Some(start) = before.rfind("{{") {
            let after = &line[start..];
            if let Some(end) = after.find("}}") {
                let var_section = &after[2..end];
                let var_name = var_section.trim();
                if Self::is_valid_variable_name(var_name) {
                    return Some(var_name.to_string());
                }
            }
        }

        // Check if we're on a [Captures] definition line (var_name: query)
        // Only if cursor is before the colon (on the variable name)
        let trimmed = line.trim();
        if let Some(colon_pos) = trimmed.find(':') {
            // Check if we're in a [Captures] section by looking at previous lines
            let mut in_captures = false;
            for i in (0..position.line as usize).rev() {
                let prev_line = lines.get(i).map(|l| l.trim()).unwrap_or("");
                if prev_line == "[Captures]" {
                    in_captures = true;
                    break;
                } else if prev_line.starts_with('[')
                    || HTTP_METHODS.iter().any(|m| prev_line.starts_with(m))
                {
                    break;
                }
            }

            if in_captures {
                let var_name = trimmed[..colon_pos].trim();
                // Check if cursor is on the variable name part
                let line_start = line.len() - line.trim_start().len();
                let var_end = line_start + var_name.len();
                if col <= var_end && Self::is_valid_variable_name(var_name) {
                    return Some(var_name.to_string());
                }
            }
        }

        None
    }

    fn get_status_code_hover(&self, content: &str, position: Position) -> Option<String> {
        let lines: Vec<&str> = content.lines().collect();
        let line = lines.get(position.line as usize)?;
        let col = byte_col(line, position.character);

        let trimmed = line.trim();
        if !trimmed.starts_with("HTTP") {
            return None;
        }

        let words: Vec<&str> = trimmed.split_whitespace().collect();
        if words.len() < 2 {
            return None;
        }

        for word in &words {
            let word_start = line.find(word).unwrap_or(0);
            let word_end = word_start + word.len();

            if col >= word_start && col <= word_end {
                if let Ok(code) = word.parse::<u16>() {
                    for (status_code, name, desc) in HTTP_STATUS_CODES {
                        if *status_code == code {
                            return Some(format!("**HTTP {} {}**\n\n{}", code, name, desc));
                        }
                    }
                    return Some(format!("**HTTP {}**\n\nUnknown status code", code));
                }
            }
        }

        None
    }

    /// Hover for `[Asserts]` section header: summary of all assertions for the entry.
    fn get_assert_section_hover(
        &self,
        uri: &Url,
        line_1based: u32,
        file_lines: &[&str],
    ) -> Option<String> {
        let workspace_root = self.get_workspace_root(uri)?;
        let cache = load_valid_cache(uri, &workspace_root)?;

        let entry = cache
            .entries
            .iter()
            .find(|e| line_1based >= e.line && line_1based < e.end_line)?;

        format_assert_section_hover(entry, file_lines, &cache.timestamp)
    }

    /// Hover for an individual assert line: pass/fail result.
    fn get_assert_line_hover(&self, uri: &Url, line_1based: u32) -> Option<String> {
        let workspace_root = self.get_workspace_root(uri)?;
        let cache = load_valid_cache(uri, &workspace_root)?;

        let entry = cache
            .entries
            .iter()
            .find(|e| line_1based >= e.line && line_1based < e.end_line)?;

        format_assert_line_hover(entry, line_1based)
    }
}

// ============================================================================
// LSP Implementation
// ============================================================================

#[tower_lsp::async_trait]
impl LanguageServer for HurlLanguageServer {
    async fn initialize(&self, params: InitializeParams) -> Result<InitializeResult> {
        log("LSP initialize called");
        if let Some(false) = params
            .initialization_options
            .as_ref()
            .and_then(|o| o.get("runDiagnostics"))
            .and_then(|v| v.as_bool())
        {
            self.cache_diagnostics
                .store(false, std::sync::atomic::Ordering::Relaxed);
        }
        let client_code_actions = params
            .initialization_options
            .as_ref()
            .and_then(|o| o.get("clientCodeActions"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if let Some(active) = params
            .initialization_options
            .as_ref()
            .and_then(|o| o.get("activeProfiles"))
            .and_then(|v| v.as_object())
        {
            for (root, profile) in active {
                if let Some(p) = profile.as_str().filter(|p| !p.is_empty()) {
                    self.active_profiles
                        .insert(root_key(Path::new(root)), p.to_string());
                }
            }
        }

        if let Some(folders) = params.workspace_folders {
            for folder in folders {
                if let Ok(path) = folder.uri.to_file_path() {
                    self.refresh_variables(&path).await;
                }
            }
        } else if let Some(root_uri) = params.root_uri {
            if let Ok(path) = root_uri.to_file_path() {
                self.refresh_variables(&path).await;
            }
        }

        Ok(InitializeResult {
            capabilities: ServerCapabilities {
                text_document_sync: Some(TextDocumentSyncCapability::Options(
                    TextDocumentSyncOptions {
                        open_close: Some(true),
                        change: Some(TextDocumentSyncKind::FULL),
                        save: Some(TextDocumentSyncSaveOptions::SaveOptions(SaveOptions {
                            include_text: Some(true),
                        })),
                        ..Default::default()
                    },
                )),
                completion_provider: Some(CompletionOptions {
                    trigger_characters: Some(vec![
                        // Symbols
                        "{".to_string(),
                        "[".to_string(),
                        "<".to_string(),
                        ":".to_string(),
                        " ".to_string(),
                        "\"".to_string(),
                        "/".to_string(),
                        ".".to_string(),
                        "@".to_string(),
                        // Letters - trigger on any letter for responsive completion
                        "a".to_string(),
                        "b".to_string(),
                        "c".to_string(),
                        "d".to_string(),
                        "e".to_string(),
                        "f".to_string(),
                        "g".to_string(),
                        "h".to_string(),
                        "i".to_string(),
                        "j".to_string(),
                        "k".to_string(),
                        "l".to_string(),
                        "m".to_string(),
                        "n".to_string(),
                        "o".to_string(),
                        "p".to_string(),
                        "q".to_string(),
                        "r".to_string(),
                        "s".to_string(),
                        "t".to_string(),
                        "u".to_string(),
                        "v".to_string(),
                        "w".to_string(),
                        "x".to_string(),
                        "y".to_string(),
                        "z".to_string(),
                        "A".to_string(),
                        "B".to_string(),
                        "C".to_string(),
                        "D".to_string(),
                        "E".to_string(),
                        "F".to_string(),
                        "G".to_string(),
                        "H".to_string(),
                        "I".to_string(),
                        "J".to_string(),
                        "K".to_string(),
                        "L".to_string(),
                        "M".to_string(),
                        "N".to_string(),
                        "O".to_string(),
                        "P".to_string(),
                        "Q".to_string(),
                        "R".to_string(),
                        "S".to_string(),
                        "T".to_string(),
                        "U".to_string(),
                        "V".to_string(),
                        "W".to_string(),
                        "X".to_string(),
                        "Y".to_string(),
                        "Z".to_string(),
                        // Numbers (for status codes)
                        "0".to_string(),
                        "1".to_string(),
                        "2".to_string(),
                        "3".to_string(),
                        "4".to_string(),
                        "5".to_string(),
                        "6".to_string(),
                        "7".to_string(),
                        "8".to_string(),
                        "9".to_string(),
                    ]),
                    resolve_provider: Some(false),
                    ..Default::default()
                }),
                hover_provider: Some(HoverProviderCapability::Simple(true)),
                semantic_tokens_provider: Some(
                    SemanticTokensServerCapabilities::SemanticTokensOptions(
                        SemanticTokensOptions {
                            legend: semantic::legend(),
                            full: Some(SemanticTokensFullOptions::Bool(true)),
                            range: Some(false),
                            ..Default::default()
                        },
                    ),
                ),
                definition_provider: Some(OneOf::Left(true)),
                references_provider: Some(OneOf::Left(true)),
                document_symbol_provider: Some(OneOf::Left(true)),
                document_formatting_provider: Some(OneOf::Left(true)),
                // Editors without their own (the VS Code extension has richer ones and
                // says so with `clientCodeActions`) get folding and quick fixes here.
                folding_range_provider: (!client_code_actions)
                    .then_some(FoldingRangeProviderCapability::Simple(true)),
                code_action_provider: (!client_code_actions).then(|| {
                    CodeActionProviderCapability::Options(CodeActionOptions {
                        code_action_kinds: Some(vec![CodeActionKind::QUICKFIX]),
                        ..Default::default()
                    })
                }),
                code_lens_provider: Some(CodeLensOptions {
                    resolve_provider: Some(false),
                }),
                ..Default::default()
            },
            ..Default::default()
        })
    }

    async fn initialized(&self, _: InitializedParams) {
        log("initialized notification received");

        // Register file watcher for schema files
        let registration = Registration {
            id: "schema-watcher".to_string(),
            method: "workspace/didChangeWatchedFiles".to_string(),
            register_options: Some(
                serde_json::to_value(DidChangeWatchedFilesRegistrationOptions {
                    watchers: vec![
                        FileSystemWatcher {
                            glob_pattern: GlobPattern::String("**/*.schema.json".to_string()),
                            kind: Some(WatchKind::all()),
                        },
                        FileSystemWatcher {
                            glob_pattern: GlobPattern::String("**/schemas.json".to_string()),
                            kind: Some(WatchKind::all()),
                        },
                        // Folders too: of a new folder with files in it (a pull, a checkout),
                        // editors may only report the folder.
                        FileSystemWatcher {
                            glob_pattern: GlobPattern::String("**/.hurl/schemas/**".to_string()),
                            kind: Some(WatchKind::all()),
                        },
                    ],
                })
                .unwrap(),
            ),
        };
        if let Err(e) = self.client.register_capability(vec![registration]).await {
            log(&format!("Failed to register schema file watcher: {}", e));
        }
        // Schemas read before the client was watching may be out of date (an API sync right
        // after startup writes them), and no event will say so: read them again.
        self.schemas.clear();

        self.client
            .log_message(MessageType::INFO, "Hurl LSP initialized")
            .await;
        log("initialized complete");
    }

    async fn shutdown(&self) -> Result<()> {
        Ok(())
    }

    async fn did_open(&self, params: DidOpenTextDocumentParams) {
        log(&format!("did_open: {}", params.text_document.uri));
        let uri = params.text_document.uri.clone();
        let content = params.text_document.text.clone();
        self.documents.insert(uri.to_string(), content.clone());

        log("did_open: getting workspace root");
        if let Some(root) = self.get_workspace_root(&uri) {
            log(&format!("did_open: refreshing variables from {:?}", root));
            self.refresh_variables(&root).await;
        }

        log("did_open: publishing diagnostics");
        self.publish_diagnostics(&uri, &content).await;
        log("did_open: complete");
    }

    async fn did_change(&self, params: DidChangeTextDocumentParams) {
        let uri = params.text_document.uri.clone();
        if let Some(change) = params.content_changes.into_iter().last() {
            let content = change.text.clone();
            self.documents.insert(uri.to_string(), content.clone());
            self.publish_diagnostics(&uri, &content).await;
        }
    }

    async fn did_save(&self, params: DidSaveTextDocumentParams) {
        let uri = params.text_document.uri;
        let path = uri.path();

        if defines_variables(path) {
            if let Some(root) = self.get_workspace_root(&uri) {
                self.variables_changed(&root).await;
            }
        }

        // Reload schemas when a schema file is saved
        if path.ends_with(".schema.json") || path.ends_with("schemas.json") {
            self.reload_schemas(path).await;
        }

        // Clone before awaiting: a map guard held across `.await` blocks every handler that
        // writes the same shard (didOpen/didChange), and tower-lsp polls all handlers on one
        // task, so the server would hang. Saving many files at once (an API sync) did that.
        let content = self.documents.get(&uri.to_string()).map(|c| c.clone());
        if let Some(content) = content {
            self.publish_diagnostics(&uri, &content).await;
        }
    }

    async fn did_change_watched_files(&self, params: DidChangeWatchedFilesParams) {
        let mut schemas = false;
        let mut levels: Vec<PathBuf> = Vec::new();
        for event in &params.changes {
            let path = event.uri.path();
            if path.ends_with(".schema.json")
                || path.ends_with("schemas.json")
                || path.contains("/.hurl/schemas/")
            {
                if !schemas {
                    self.reload_schemas(path).await;
                    schemas = true; // One reload is enough
                }
            } else if defines_variables(path) {
                // A .env, settings.json or .hurl file changed on disk (an edit, a script's
                // vars.persist, a git pull): its variables feed hovers and checks.
                if let Some(root) = self.get_workspace_root(&event.uri) {
                    if !levels.contains(&root) {
                        levels.push(root);
                    }
                }
            }
        }
        for level in levels {
            self.variables_changed(&level).await;
        }
    }

    async fn did_close(&self, params: DidCloseTextDocumentParams) {
        let uri = params.text_document.uri.to_string();
        self.documents.remove(&uri);
    }

    async fn hover(&self, params: HoverParams) -> Result<Option<Hover>> {
        log("hover request received");
        let uri = &params.text_document_position_params.text_document.uri;
        let path = uri.path();

        // Handle .env file hover - show variable usage count
        if path.ends_with(".env") || path.contains(".env.") {
            return self
                .hover_env_file(uri, params.text_document_position_params.position)
                .await;
        }

        if settings_file::is_settings(path) {
            let content = self.documents.get(&uri.to_string()).map(|c| c.clone());
            let position = params.text_document_position_params.position;
            return Ok(content.and_then(|c| settings_file::hover(&c, position)));
        }

        if !path.ends_with(".hurl") {
            return Ok(None);
        }

        let uri_str = uri.to_string();
        let content = match self.documents.get(&uri_str) {
            Some(c) => c.clone(),
            None => return Ok(None),
        };

        let position = params.text_document_position_params.position;
        let lines: Vec<&str> = content.lines().collect();
        let line = match lines.get(position.line as usize) {
            Some(l) => *l,
            None => return Ok(None),
        };

        // [Asserts] section header hover
        let trimmed_line = line.trim();
        if trimmed_line == "[Asserts]" {
            let line_1based = position.line + 1;
            if let Some(hover_text) = self.get_assert_section_hover(uri, line_1based, &lines) {
                return Ok(Some(Hover {
                    contents: HoverContents::Markup(MarkupContent {
                        kind: MarkupKind::Markdown,
                        value: hover_text,
                    }),
                    range: None,
                }));
            }
        }

        // Individual assert line hover (only inside [Asserts] section)
        {
            let doc_ctx = get_document_context(&lines, position.line as usize);
            if matches!(&doc_ctx, DocumentContext::InSection(s) if s == "[Asserts]") {
                let line_1based = position.line + 1;
                if let Some(hover_text) = self.get_assert_line_hover(uri, line_1based) {
                    return Ok(Some(Hover {
                        contents: HoverContents::Markup(MarkupContent {
                            kind: MarkupKind::Markdown,
                            value: hover_text,
                        }),
                        range: None,
                    }));
                }
            }
        }

        // HTTP status code hover
        if let Some(hover_text) = self.get_status_code_hover(&content, position) {
            return Ok(Some(Hover {
                contents: HoverContents::Markup(MarkupContent {
                    kind: MarkupKind::Markdown,
                    value: hover_text,
                }),
                range: None,
            }));
        }

        // Hurl keywords (queries, filters, predicates, options, sections, functions), by role.
        let col = position.character as usize;
        {
            let section = match get_document_context(&lines, position.line as usize) {
                DocumentContext::InSection(s) => Some(s),
                _ => None,
            };
            if let Some(text) =
                spec::hover(line, byte_col(line, position.character), section.as_deref())
            {
                return Ok(Some(Hover {
                    contents: HoverContents::Markup(MarkupContent {
                        kind: MarkupKind::Markdown,
                        value: text,
                    }),
                    range: None,
                }));
            }
        }

        // File path hover (for file,path; syntax)
        if let Some((file_path, start_col, end_col)) = Self::get_file_path_at_position(line, col) {
            if let Some(file_root) = self.file_root_for(uri) {
                if let Some(hover_text) = self.get_file_content_preview(&file_root, &file_path, 10)
                {
                    return Ok(Some(Hover {
                        contents: HoverContents::Markup(MarkupContent {
                            kind: MarkupKind::Markdown,
                            value: hover_text,
                        }),
                        range: Some(Range {
                            start: Position {
                                line: position.line,
                                character: start_col as u32,
                            },
                            end: Position {
                                line: position.line,
                                character: end_col as u32,
                            },
                        }),
                    }));
                }
            }
        }

        // Schema property hover (for JSON body property keys)
        if self.is_in_json_body(&lines, position.line as usize) {
            if let Some((key_name, key_start, key_end)) =
                get_json_property_key_at_position(line, col)
            {
                if let Some(workspace_root) = self.get_workspace_root(uri) {
                    let root_key = workspace_root.to_string_lossy().to_string();
                    let schemas = self
                        .schemas
                        .entry(root_key.clone())
                        .or_insert_with(|| self.load_schemas(&workspace_root));

                    if let Some(entry_url) =
                        self.find_current_entry_url(&lines, position.line as usize)
                    {
                        let entry_method =
                            find_current_entry_method(&lines, position.line as usize);
                        if let Some(schema) = self.find_schema(
                            &schemas.request_schemas,
                            &entry_url,
                            Some("application/json"),
                            entry_method.as_deref(),
                        ) {
                            if let Some(props) = schema
                                .schema_json
                                .get("properties")
                                .and_then(|v| v.as_object())
                            {
                                if let Some(prop_schema) = props.get(&key_name) {
                                    let schema_name = schema
                                        .path
                                        .file_stem()
                                        .map(|s| {
                                            let name = s.to_string_lossy().to_string();
                                            name.trim_end_matches(".schema").to_string()
                                        })
                                        .unwrap_or_else(|| "schema".to_string());

                                    let required: Vec<&str> = schema
                                        .schema_json
                                        .get("required")
                                        .and_then(|v| v.as_array())
                                        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
                                        .unwrap_or_default();
                                    let is_required = required.contains(&key_name.as_str());

                                    let hover_text = build_schema_property_docs(
                                        &key_name,
                                        prop_schema,
                                        &schema_name,
                                        is_required,
                                    );

                                    return Ok(Some(Hover {
                                        contents: HoverContents::Markup(MarkupContent {
                                            kind: MarkupKind::Markdown,
                                            value: hover_text,
                                        }),
                                        range: Some(Range {
                                            start: Position {
                                                line: position.line,
                                                character: key_start as u32,
                                            },
                                            end: Position {
                                                line: position.line,
                                                character: key_end as u32,
                                            },
                                        }),
                                    }));
                                }
                            }
                        }
                    }
                }
            }
        }

        // Variable hover
        let var_name = match self.get_variable_at_position(&content, position) {
            Some(name) => name,
            None => return Ok(None),
        };

        let vars = self.get_variables(uri).await;
        let var_info = match vars.get(&var_name) {
            Some(v) => v,
            None => return Ok(None),
        };

        let hover_text = self.format_variable_hover(&var_name, var_info);

        Ok(Some(Hover {
            contents: HoverContents::Markup(MarkupContent {
                kind: MarkupKind::Markdown,
                value: hover_text,
            }),
            range: None,
        }))
    }

    async fn goto_definition(
        &self,
        params: GotoDefinitionParams,
    ) -> Result<Option<GotoDefinitionResponse>> {
        let uri = &params.text_document_position_params.text_document.uri;

        if !uri.path().ends_with(".hurl") {
            return Ok(None);
        }

        let uri_str = uri.to_string();
        let content = match self.documents.get(&uri_str) {
            Some(c) => c.clone(),
            None => return Ok(None),
        };

        let position = params.text_document_position_params.position;
        let lines: Vec<&str> = content.lines().collect();
        let line = lines.get(position.line as usize).unwrap_or(&"");
        let col = position.character as usize;

        // A hook comment's script: go to its exported hook function.
        if let Some(root) = self.get_workspace_root(uri) {
            if let Some(location) =
                script_hooks::definition(line, col as u32, &root.join(script_hooks::SCRIPTS_DIR))
            {
                return Ok(Some(GotoDefinitionResponse::Scalar(location)));
            }
        }

        // Check for file path (file,path; syntax)
        if let Some((file_path, _, _)) = Self::get_file_path_at_position(line, col) {
            if let Some(file_root) = self.file_root_for(uri) {
                let full_path = file_root.join(&file_path);
                if full_path.exists() {
                    if let Ok(file_uri) = Url::from_file_path(&full_path) {
                        let location = Location {
                            uri: file_uri,
                            range: Range {
                                start: Position {
                                    line: 0,
                                    character: 0,
                                },
                                end: Position {
                                    line: 0,
                                    character: 0,
                                },
                            },
                        };
                        return Ok(Some(GotoDefinitionResponse::Scalar(location)));
                    }
                }
            }
        }

        // Go-to-definition for JSON body property keys -> schema file
        if self.is_in_json_body(&lines, position.line as usize) {
            if let Some((key_name, _, _)) = get_json_property_key_at_position(line, col) {
                if let Some(workspace_root) = self.get_workspace_root(uri) {
                    let root_key = workspace_root.to_string_lossy().to_string();
                    let schemas = self
                        .schemas
                        .entry(root_key.clone())
                        .or_insert_with(|| self.load_schemas(&workspace_root));

                    if let Some(entry_url) =
                        self.find_current_entry_url(&lines, position.line as usize)
                    {
                        let entry_method =
                            find_current_entry_method(&lines, position.line as usize);
                        if let Some(schema) = self.find_schema(
                            &schemas.request_schemas,
                            &entry_url,
                            Some("application/json"),
                            entry_method.as_deref(),
                        ) {
                            if let Some(props) = schema
                                .schema_json
                                .get("properties")
                                .and_then(|v| v.as_object())
                            {
                                if props.contains_key(&key_name) {
                                    let target_line =
                                        Self::find_property_line_in_schema(&schema.path, &key_name)
                                            .unwrap_or(0);
                                    if let Ok(schema_uri) = Url::from_file_path(&schema.path) {
                                        let location = Location {
                                            uri: schema_uri,
                                            range: Range {
                                                start: Position {
                                                    line: target_line,
                                                    character: 0,
                                                },
                                                end: Position {
                                                    line: target_line,
                                                    character: 0,
                                                },
                                            },
                                        };
                                        return Ok(Some(GotoDefinitionResponse::Scalar(location)));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Check for variable
        let var_name = match self.get_variable_at_position(&content, position) {
            Some(name) => name,
            None => return Ok(None),
        };

        let vars = self.get_variables(uri).await;
        let var_info = match vars.get(&var_name) {
            Some(v) => v,
            None => return Ok(None),
        };

        let var_loc = match var_info.effective() {
            Some(v) => v,
            None => return Ok(None),
        };

        let location = Location {
            uri: var_loc.uri.clone(),
            range: Range {
                start: Position {
                    line: var_loc.line,
                    character: var_loc.column,
                },
                end: Position {
                    line: var_loc.line,
                    character: var_loc.column + var_name.len() as u32,
                },
            },
        };

        Ok(Some(GotoDefinitionResponse::Scalar(location)))
    }

    async fn references(&self, params: ReferenceParams) -> Result<Option<Vec<Location>>> {
        let uri = &params.text_document_position.text_document.uri;
        let position = params.text_document_position.position;
        log(&format!(
            "references request: {} line {} char {}",
            uri.path(),
            position.line,
            position.character
        ));

        // Get variable name at cursor position
        let var_name = if uri.path().ends_with(".hurl") {
            // In .hurl file - check if on a variable usage
            let uri_str = uri.to_string();
            let content = match self.documents.get(&uri_str) {
                Some(c) => c.clone(),
                None => return Ok(None),
            };
            self.get_variable_at_position(&content, position)
        } else if uri.path().ends_with(".env") || uri.path().contains(".env.") {
            // In .env file - get variable name from definition
            self.get_env_variable_at_position(uri, position).await
        } else if uri.path().ends_with("hurl.config") {
            // In hurl.config - get variable name from [variables] section
            self.get_config_variable_at_position(uri, position).await
        } else {
            None
        };

        let var_name = match var_name {
            Some(name) => name,
            None => return Ok(None),
        };

        // Find all references to this variable in .hurl files
        let mut locations = Vec::new();

        // Get workspace root
        let workspace_root = match self.get_workspace_root(uri) {
            Some(root) => root,
            None => return Ok(None),
        };

        // Also include the definition location if requested
        if params.context.include_declaration {
            let vars = self.get_variables(uri).await;
            if let Some(var_info) = vars.get(&var_name) {
                if let Some(var_loc) = var_info.effective() {
                    locations.push(Location {
                        uri: var_loc.uri.clone(),
                        range: Range {
                            start: Position {
                                line: var_loc.line,
                                character: var_loc.column,
                            },
                            end: Position {
                                line: var_loc.line,
                                character: var_loc.column + var_name.len() as u32,
                            },
                        },
                    });
                }
            }
        }

        // Search all .hurl files for usages of {{var_name}}
        let pattern = format!("{{{{{}}}}}", var_name);
        if let Ok(walker) = GlobWalkerBuilder::from_patterns(&workspace_root, &["**/*.hurl"])
            .max_depth(MAX_SEARCH_DEPTH)
            .build()
        {
            for entry in walker.filter_map(|e| e.ok()) {
                if let Ok(content) = fs::read_to_string(entry.path()) {
                    if let Ok(file_uri) = Url::from_file_path(entry.path()) {
                        // Find all occurrences of {{var_name}} in this file
                        for (line_num, line) in content.lines().enumerate() {
                            let mut search_start = 0;
                            while let Some(pos) = line[search_start..].find(&pattern) {
                                let col = search_start + pos;
                                locations.push(Location {
                                    uri: file_uri.clone(),
                                    range: Range {
                                        start: Position {
                                            line: line_num as u32,
                                            character: col as u32,
                                        },
                                        end: Position {
                                            line: line_num as u32,
                                            character: (col + pattern.len()) as u32,
                                        },
                                    },
                                });
                                search_start = col + pattern.len();
                            }
                        }
                    }
                }
            }
        }

        // Also search the captures that runs with the selected profile kept
        let profile = self
            .active_profiles
            .get(&root_key(&workspace_root))
            .map(|p| p.value().clone());
        let cache_path = capture_file(&workspace_root, profile.as_deref());
        if cache_path.exists() {
            if let Ok(content) = fs::read_to_string(&cache_path) {
                if let Ok(file_uri) = Url::from_file_path(&cache_path) {
                    // Look for VAR_NAME= at start of line
                    let var_pattern = format!("{}=", var_name);
                    for (line_num, line) in content.lines().enumerate() {
                        if line.starts_with(&var_pattern) {
                            locations.push(Location {
                                uri: file_uri.clone(),
                                range: Range {
                                    start: Position {
                                        line: line_num as u32,
                                        character: 0,
                                    },
                                    end: Position {
                                        line: line_num as u32,
                                        character: var_name.len() as u32,
                                    },
                                },
                            });
                        }
                    }
                }
            }
        }

        if locations.is_empty() {
            Ok(None)
        } else {
            Ok(Some(locations))
        }
    }

    async fn semantic_tokens_full(
        &self,
        params: SemanticTokensParams,
    ) -> Result<Option<SemanticTokensResult>> {
        if settings_file::is_settings(params.text_document.uri.path()) {
            return Ok(None);
        }
        let uri = params.text_document.uri.to_string();
        let Some(content) = self.documents.get(&uri).map(|c| c.clone()) else {
            return Ok(None);
        };
        Ok(Some(SemanticTokensResult::Tokens(SemanticTokens {
            result_id: None,
            data: semantic::encode(&semantic::tokens(&content)),
        })))
    }

    async fn document_symbol(
        &self,
        params: DocumentSymbolParams,
    ) -> Result<Option<DocumentSymbolResponse>> {
        let uri = &params.text_document.uri;

        if !uri.path().ends_with(".hurl") {
            return Ok(None);
        }

        let uri_str = uri.to_string();
        let content = match self.documents.get(&uri_str) {
            Some(c) => c.clone(),
            None => return Ok(None),
        };

        let symbols = self.get_document_symbols(&content);
        Ok(Some(DocumentSymbolResponse::Nested(symbols)))
    }

    async fn folding_range(&self, params: FoldingRangeParams) -> Result<Option<Vec<FoldingRange>>> {
        if settings_file::is_settings(params.text_document.uri.path()) {
            return Ok(None);
        }
        let uri = params.text_document.uri.to_string();
        let Some(content) = self.documents.get(&uri).map(|c| c.clone()) else {
            return Ok(None);
        };
        Ok(Some(folding_ranges(&content)))
    }

    async fn code_action(&self, params: CodeActionParams) -> Result<Option<CodeActionResponse>> {
        let uri = params.text_document.uri.clone();
        if settings_file::is_settings(uri.path()) {
            let fixes = settings_file::fixes(&uri, &params.context.diagnostics);
            return Ok((!fixes.is_empty()).then_some(fixes));
        }
        let Some(content) = self.documents.get(&uri.to_string()).map(|c| c.clone()) else {
            return Ok(None);
        };
        let vars = self.get_variables(&uri).await;
        let mut known: Vec<String> = vars.keys().cloned().collect();
        known.extend(captured_names(&content));
        let lines: Vec<&str> = content.lines().collect();
        let actions = quick_fixes(&uri, &lines, &params.context.diagnostics, &known);
        Ok((!actions.is_empty()).then_some(actions))
    }

    async fn formatting(&self, params: DocumentFormattingParams) -> Result<Option<Vec<TextEdit>>> {
        let uri = &params.text_document.uri;

        if !uri.path().ends_with(".hurl") {
            return Ok(None);
        }

        let uri_str = uri.to_string();
        let content = match self.documents.get(&uri_str) {
            Some(c) => c.clone(),
            None => return Ok(None),
        };

        Ok(self.format_document(&content))
    }

    async fn code_lens(&self, params: CodeLensParams) -> Result<Option<Vec<CodeLens>>> {
        let uri = &params.text_document.uri;

        if !uri.path().ends_with(".hurl") {
            return Ok(None);
        }

        let uri_str = uri.to_string();
        let content = match self.documents.get(&uri_str) {
            Some(c) => c.clone(),
            None => return Ok(None),
        };

        let mut lenses = Vec::new();
        let file_path = uri.path();

        // Find all HTTP entry lines (GET, POST, etc.)
        let mut entry_index = 0;
        for (line_num, line) in content.lines().enumerate() {
            let trimmed = line.trim();

            // Skip comments and empty lines
            if trimmed.is_empty() || trimmed.starts_with('#') {
                continue;
            }

            // Check if this is an HTTP method line
            if is_http_method_line(trimmed) {
                entry_index += 1;

                // Extract method and URL for display
                let parts: Vec<&str> = trimmed.splitn(2, ' ').collect();
                let _method = parts.first().unwrap_or(&"");
                let _url = parts.get(1).unwrap_or(&"").trim();

                let range = Range {
                    start: Position {
                        line: line_num as u32,
                        character: 0,
                    },
                    end: Position {
                        line: line_num as u32,
                        character: line.len() as u32,
                    },
                };

                // Run this entry
                lenses.push(CodeLens {
                    range,
                    command: Some(Command {
                        title: "▶ Run".to_string(),
                        command: "hurl.runEntry".to_string(),
                        arguments: Some(vec![
                            serde_json::json!(file_path),
                            serde_json::json!(entry_index),
                            serde_json::json!(line_num + 1),
                        ]),
                    }),
                    data: None,
                });

                // Debug this entry
                lenses.push(CodeLens {
                    range,
                    command: Some(Command {
                        title: "🐛 Debug".to_string(),
                        command: "hurl.debugEntry".to_string(),
                        arguments: Some(vec![
                            serde_json::json!(file_path),
                            serde_json::json!(entry_index),
                            serde_json::json!(line_num + 1),
                        ]),
                    }),
                    data: None,
                });
            }
        }

        // Add "Run All" lens at the top if there are entries
        if entry_index > 0 {
            lenses.insert(
                0,
                CodeLens {
                    range: Range {
                        start: Position {
                            line: 0,
                            character: 0,
                        },
                        end: Position {
                            line: 0,
                            character: 0,
                        },
                    },
                    command: Some(Command {
                        title: format!(
                            "▶ Run All ({} {})",
                            entry_index,
                            if entry_index == 1 { "entry" } else { "entries" }
                        ),
                        command: "hurl.runFile".to_string(),
                        arguments: Some(vec![serde_json::json!(file_path)]),
                    }),
                    data: None,
                },
            );

            // Add "Debug All" lens
            lenses.insert(
                1,
                CodeLens {
                    range: Range {
                        start: Position {
                            line: 0,
                            character: 0,
                        },
                        end: Position {
                            line: 0,
                            character: 0,
                        },
                    },
                    command: Some(Command {
                        title: "🐛 Debug All".to_string(),
                        command: "hurl.debugFile".to_string(),
                        arguments: Some(vec![serde_json::json!(file_path)]),
                    }),
                    data: None,
                },
            );

            // Add profile-specific run lenses if profiles exist
            if let Some(workspace_root) = self.get_workspace_root(uri) {
                let root_key = workspace_root.to_string_lossy().to_string();
                if let Some(profiles) = self.profiles.get(&root_key) {
                    // After "Run All" and "Debug All".
                    for (insert_pos, profile_name) in (2..).zip(profiles.iter()) {
                        lenses.insert(
                            insert_pos,
                            CodeLens {
                                range: Range {
                                    start: Position {
                                        line: 0,
                                        character: 0,
                                    },
                                    end: Position {
                                        line: 0,
                                        character: 0,
                                    },
                                },
                                command: Some(Command {
                                    title: format!("▶ Run [{}]", profile_name),
                                    command: "hurl.runFileWithProfile".to_string(),
                                    arguments: Some(vec![
                                        serde_json::json!(file_path),
                                        serde_json::json!(profile_name),
                                    ]),
                                }),
                                data: None,
                            },
                        );
                    }
                }
            }
        }

        Ok(Some(lenses))
    }

    async fn completion(&self, params: CompletionParams) -> Result<Option<CompletionResponse>> {
        let started = std::time::Instant::now();
        let uri = params.text_document_position.text_document.uri.clone();
        let position = params.text_document_position.position;
        let result = self.completion_inner(params).await;
        tracing::debug!(
            target: "hurl_lsp",
            uri = %uri,
            line = position.line + 1,
            character = position.character,
            items = match &result {
                Ok(Some(CompletionResponse::Array(a))) => a.len(),
                Ok(Some(CompletionResponse::List(l))) => l.items.len(),
                _ => 0,
            },
            ms = started.elapsed().as_millis() as u64,
            "completion"
        );
        result
    }
}

impl HurlLanguageServer {
    #[allow(clippy::type_complexity)]
    async fn completion_inner(
        &self,
        params: CompletionParams,
    ) -> Result<Option<CompletionResponse>> {
        let uri = &params.text_document_position.text_document.uri;
        let position = params.text_document_position.position;
        // The list opened because of a character such as `/`, not on request.
        let by_character = params
            .context
            .as_ref()
            .is_some_and(|c| c.trigger_kind == CompletionTriggerKind::TRIGGER_CHARACTER);

        if settings_file::is_settings(uri.path()) {
            let content = self.documents.get(&uri.to_string()).map(|c| c.clone());
            return Ok(content
                .map(|c| CompletionResponse::Array(settings_file::completions(&c, position))));
        }

        if !uri.path().ends_with(".hurl") {
            return Ok(None);
        }

        let uri_str = uri.to_string();
        let content = match self.documents.get(&uri_str) {
            Some(c) => c.clone(),
            None => return Ok(None),
        };

        // `# @before ` / `# @after `: hook phases and script names.
        if let Some(root) = self.get_workspace_root(uri) {
            if let Some(line) = content.lines().nth(position.line as usize) {
                let before: String = line.chars().take(position.character as usize).collect();
                if let Some(items) =
                    script_hooks::completions(&before, &root.join(script_hooks::SCRIPTS_DIR))
                {
                    return Ok(Some(CompletionResponse::Array(items)));
                }
            }
        }

        // Inside `jsonpath "$...`, `xpath "/...` or `header "...`: complete from this
        // request's last cached response.
        if let Some(items) = self.cached_jsonpath_completions(uri, &content, position) {
            return Ok(Some(CompletionResponse::Array(items)));
        }

        let context = self.get_completion_context(&content, position);
        log(&format!(
            "completion at line {} char {}: {:?}",
            position.line, position.character, context
        ));
        let mut items = Vec::new();

        match context {
            CompletionContext::LineStart => {
                // HTTP methods
                for method in HTTP_METHODS {
                    items.push(CompletionItem {
                        label: method.to_string(),
                        kind: Some(CompletionItemKind::KEYWORD),
                        detail: Some("HTTP method".to_string()),
                        insert_text: Some(format!("{} ", method)),
                        ..Default::default()
                    });
                }

                // HTTP response - include all versions so they filter as user types
                items.push(CompletionItem {
                    label: "HTTP".to_string(),
                    kind: Some(CompletionItemKind::KEYWORD),
                    detail: Some("HTTP response (any version)".to_string()),
                    insert_text: Some("HTTP ".to_string()),
                    ..Default::default()
                });
                for version in &["HTTP/1.0", "HTTP/1.1", "HTTP/2", "HTTP/3"] {
                    items.push(CompletionItem {
                        label: version.to_string(),
                        kind: Some(CompletionItemKind::KEYWORD),
                        detail: Some("HTTP response with version".to_string()),
                        insert_text: Some(format!("{} ", version)),
                        ..Default::default()
                    });
                }

                // Sections
                for (section, desc) in REQUEST_SECTIONS.iter().chain(RESPONSE_SECTIONS.iter()) {
                    items.push(CompletionItem {
                        label: section.to_string(),
                        kind: Some(CompletionItemKind::MODULE),
                        detail: Some(desc.to_string()),
                        ..Default::default()
                    });
                }

                // Snippets
                for (trigger, label, snippet, doc) in SNIPPETS {
                    items.push(CompletionItem {
                        label: format!("snippet: {}", trigger),
                        kind: Some(CompletionItemKind::SNIPPET),
                        detail: Some(label.to_string()),
                        documentation: Some(Documentation::String(doc.to_string())),
                        insert_text: Some(snippet.to_string()),
                        insert_text_format: Some(InsertTextFormat::SNIPPET),
                        sort_text: Some(format!("~{}", trigger)), // Sort after regular items
                        ..Default::default()
                    });
                }
            }

            CompletionContext::MethodUrl => {
                // Smart URL completion: learn from other entries in the document
                let vars = self.get_variables(uri).await;
                let var_re = &*VAR_REGEX;

                // Get current line context
                let lines: Vec<&str> = content.lines().collect();
                let current_line = lines.get(position.line as usize).copied().unwrap_or("");
                let col = byte_col(current_line, position.character);
                let text_before_cursor = &current_line[..col];

                // Extract the URL part after the method
                let current_url_part = HTTP_METHODS
                    .iter()
                    .find(|m| text_before_cursor.trim().to_uppercase().starts_with(*m))
                    .map(|m| text_before_cursor.trim()[m.len()..].trim_start())
                    .unwrap_or("");

                // Check if cursor is after a slash (to avoid //)
                let ends_with_slash = current_url_part.ends_with('/');

                // Variables already in current URL (lower priority, not excluded)
                let vars_in_current_url: Vec<String> = var_re
                    .captures_iter(current_url_part)
                    .filter_map(|cap| cap.get(1).map(|m| m.as_str().to_string()))
                    .collect();

                // 1. Extract patterns from other method lines
                struct UrlPattern {
                    full_url: String,
                    method: String,
                    line_num: usize,
                    path: Option<String>,
                    vars: Vec<String>,
                }
                let mut patterns: Vec<UrlPattern> = Vec::new();

                for (line_num, line) in content.lines().enumerate() {
                    if line_num == position.line as usize {
                        continue;
                    }

                    let trimmed = line.trim();
                    let upper = trimmed.to_uppercase();

                    for method in HTTP_METHODS {
                        if upper.starts_with(method) && trimmed.len() > method.len() {
                            let url_part = trimmed[method.len()..].trim().to_string();

                            let vars: Vec<String> = var_re
                                .captures_iter(&url_part)
                                .filter_map(|cap| cap.get(1).map(|m| m.as_str().to_string()))
                                .collect();

                            let path = url_part.find('/').map(|i| {
                                let end = url_part[i..]
                                    .find([' ', '?'])
                                    .map(|e| i + e)
                                    .unwrap_or(url_part.len());
                                url_part[i..end].to_string()
                            });

                            patterns.push(UrlPattern {
                                full_url: url_part,
                                method: method.to_string(),
                                line_num: line_num + 1,
                                path,
                                vars,
                            });
                            break;
                        }
                    }
                }

                // 2. Smart path completion - find what comes next based on current pattern
                // If user has typed "{{host}}/" look for patterns that start with "{{host}}/"
                let mut path_suggestions: Vec<(String, String, usize)> = Vec::new(); // (path_to_insert, method, line)

                for pattern in &patterns {
                    if let Some(ref path) = pattern.path {
                        // If current URL is a prefix of this pattern's URL, suggest the continuation
                        if !current_url_part.is_empty()
                            && pattern.full_url.starts_with(current_url_part)
                        {
                            let continuation = &pattern.full_url[current_url_part.len()..];
                            if !continuation.is_empty() && !continuation.starts_with(' ') {
                                // Get just the next path segment or the rest of the path
                                let insert_text =
                                    if continuation.starts_with('/') && ends_with_slash {
                                        continuation[1..].to_string() // Skip leading / if we already have one
                                    } else {
                                        continuation.to_string()
                                    };
                                if !insert_text.is_empty()
                                    && !path_suggestions.iter().any(|(p, _, _)| p == &insert_text)
                                {
                                    path_suggestions.push((
                                        insert_text,
                                        pattern.method.clone(),
                                        pattern.line_num,
                                    ));
                                }
                            }
                        }

                        // Also add full paths if we're at the start (after host variable)
                        if current_url_part.ends_with("}}") || current_url_part.ends_with("}}/") {
                            let insert_text = if ends_with_slash && path.starts_with('/') {
                                path[1..].to_string()
                            } else {
                                path.clone()
                            };
                            if !insert_text.is_empty()
                                && !path_suggestions.iter().any(|(p, _, _)| p == &insert_text)
                            {
                                path_suggestions.push((
                                    insert_text,
                                    pattern.method.clone(),
                                    pattern.line_num,
                                ));
                            }
                        }
                    }
                }

                // 3. Categorize variables by priority
                let url_keywords = [
                    "host", "url", "base", "api", "endpoint", "server", "domain", "uri", "http",
                    "https",
                ];
                let mut url_vars: Vec<(&String, &VariableInfo, Option<(String, usize)>)> =
                    Vec::new();
                let mut used_vars: Vec<(&String, &VariableInfo)> = Vec::new();
                let mut other_vars: Vec<(&String, &VariableInfo)> = Vec::new();

                // Find which vars are used in other method lines
                let vars_from_patterns: Vec<(String, String, usize)> = patterns
                    .iter()
                    .flat_map(|p| {
                        p.vars
                            .iter()
                            .map(|v| (v.clone(), p.method.clone(), p.line_num))
                    })
                    .fold(Vec::new(), |mut acc, (v, m, l)| {
                        if !acc.iter().any(|(n, _, _)| n == &v) {
                            acc.push((v, m, l));
                        }
                        acc
                    });

                for (name, info) in vars.iter() {
                    let name_lower = name.to_lowercase();
                    let already_used = vars_in_current_url.contains(name);
                    let method_usage = vars_from_patterns
                        .iter()
                        .find(|(n, _, _)| n == name)
                        .map(|(_, m, l)| (m.clone(), *l));
                    let is_url_var = url_keywords.iter().any(|kw| name_lower.contains(kw))
                        || method_usage.is_some();

                    if already_used {
                        used_vars.push((name, info));
                    } else if is_url_var {
                        url_vars.push((name, info, method_usage));
                    } else {
                        other_vars.push((name, info));
                    }
                }

                // Past the start of the URL, a plain word is text: `/token` and Enter must
                // not become `/{{token}}`. The variables are listed on request until a word
                // is typed, and again after `{{`.
                let past_start = current_url_part.contains(['/', '?', '=', '&']);
                let variable_filter = past_start.then(|| ONLY_BRACES.to_string());
                if past_start && by_character {
                    url_vars.clear();
                    other_vars.clear();
                    used_vars.clear();
                }

                // Priority 0: URL variables not yet used
                for (name, var_info, method_usage) in url_vars {
                    let base_detail = Self::format_var_detail(var_info);
                    let detail = if let Some((method, line)) = method_usage {
                        format!("{} (used in) [{} line {}]", base_detail, method, line)
                    } else {
                        format!("{} (url var)", base_detail)
                    };
                    items.push(CompletionItem {
                        label: format!("{{{{{}}}}}", name),
                        kind: Some(CompletionItemKind::VARIABLE),
                        detail: Some(detail),
                        sort_text: Some(format!("0{}", name)),
                        filter_text: variable_filter.clone(),
                        ..Default::default()
                    });
                }

                // Priority 1: Path suggestions from other entries
                for (path, method, line_num) in &path_suggestions {
                    items.push(CompletionItem {
                        label: path.clone(),
                        kind: Some(CompletionItemKind::REFERENCE),
                        detail: Some(format!("(endpoint) [{} line {}]", method, line_num)),
                        sort_text: Some(format!("1{}", path)),
                        ..Default::default()
                    });
                }

                // Priority 2: Other variables
                for (name, var_info) in other_vars {
                    items.push(CompletionItem {
                        label: format!("{{{{{}}}}}", name),
                        kind: Some(CompletionItemKind::VARIABLE),
                        detail: Some(Self::format_var_detail(var_info)),
                        sort_text: Some(format!("2{}", name)),
                        filter_text: variable_filter.clone(),
                        ..Default::default()
                    });
                }

                // Priority 3: Already-used variables (lowest)
                for (name, var_info) in used_vars {
                    items.push(CompletionItem {
                        label: format!("{{{{{}}}}}", name),
                        kind: Some(CompletionItemKind::VARIABLE),
                        detail: Some(format!("{} (in url)", Self::format_var_detail(var_info))),
                        sort_text: Some(format!("3{}", name)),
                        filter_text: variable_filter.clone(),
                        ..Default::default()
                    });
                }

                // The API's endpoints for this method, from synced descriptions
                // (`.hurl/schemas/operations.json`): `{{host}}/pets/${1:petId}`. Only
                // while writing the URL at the end of the line, not inside a variable or
                // in front of an existing URL (the edit would leave the rest behind).
                let after_cursor = current_line[col..].trim();
                let in_variable =
                    current_url_part.matches("{{").count() > current_url_part.matches("}}").count();
                let endpoint_root = (after_cursor.is_empty() && !in_variable)
                    .then(|| self.get_workspace_root(uri))
                    .flatten();
                if let Some(root) = endpoint_root {
                    let method = text_before_cursor
                        .split_whitespace()
                        .next()
                        .unwrap_or("")
                        .to_uppercase();
                    let base = ["host", "base_url", "baseUrl", "url", "api"]
                        .iter()
                        .find(|n| vars.contains_key(**n))
                        .map(|n| n.to_string())
                        .or_else(|| {
                            vars.keys()
                                .find(|k| {
                                    let l = k.to_lowercase();
                                    url_keywords.iter().any(|w| l.contains(w))
                                })
                                .cloned()
                        })
                        .unwrap_or_else(|| "host".to_string());
                    let start = col - current_url_part.len();
                    let range = Range {
                        start: Position::new(
                            position.line,
                            current_line[..start].encode_utf16().count() as u32,
                        ),
                        end: position,
                    };
                    // What was typed decides what the popup matches against (Neovim
                    // filters the typed text by prefix): the host variable, the path, or
                    // the path without its slash. The host always goes in.
                    let typed = current_url_part.trim();
                    let typed_host = var_re
                        .captures(typed)
                        .filter(|c| c.get(0).is_some_and(|m| m.start() == 0))
                        .map(|c| c[1].to_string())
                        .filter(|name| vars.contains_key(name));
                    for op in query_params::operations(&root)
                        .iter()
                        .filter(|o| method.is_empty() || o.method == method)
                    {
                        // A host variable that is already typed stays.
                        let host = typed_host
                            .clone()
                            .or_else(|| op.host_variable.clone())
                            .unwrap_or_else(|| base.clone());
                        let mut n = 0;
                        let snippet_path: String = op
                            .path
                            .split('/')
                            .map(|seg| {
                                match seg.strip_prefix('{').and_then(|x| x.strip_suffix('}')) {
                                    Some(name) => {
                                        n += 1;
                                        format!("${{{n}:{name}}}")
                                    }
                                    None => seg.replace('$', "\\$"),
                                }
                            })
                            .collect::<Vec<_>>()
                            .join("/");
                        let filter = if typed.starts_with("{{") {
                            format!("{{{{{host}}}}}{}", op.path)
                        } else if typed.starts_with('/') || typed.is_empty() {
                            op.path.clone()
                        } else {
                            op.path.trim_start_matches('/').to_string()
                        };
                        items.push(CompletionItem {
                            label: op.path.clone(),
                            kind: Some(CompletionItemKind::REFERENCE),
                            detail: Some(format!("{} {{{{{host}}}}}{} (API)", op.method, op.path)),
                            label_details: Some(CompletionItemLabelDetails {
                                detail: None,
                                description: Some(
                                    op.summary.clone().unwrap_or_else(|| op.id.clone()),
                                ),
                            }),
                            filter_text: Some(filter),
                            sort_text: Some(format!("0{}", op.path)),
                            insert_text_format: Some(InsertTextFormat::SNIPPET),
                            text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                                range,
                                new_text: format!("{{{{{host}}}}}{snippet_path}"),
                            })),
                            ..Default::default()
                        });
                    }
                }
            }

            CompletionContext::HttpVersion => {
                for version in &["HTTP/1.0", "HTTP/1.1", "HTTP/2", "HTTP/3", "HTTP"] {
                    items.push(CompletionItem {
                        label: version.to_string(),
                        kind: Some(CompletionItemKind::CONSTANT),
                        detail: Some("HTTP version".to_string()),
                        insert_text: Some(format!("{} ", version)),
                        ..Default::default()
                    });
                }
            }

            CompletionContext::Section => {
                // Replace from the `[` through any auto-closed `]` right after the cursor.
                let line_text = content.lines().nth(position.line as usize).unwrap_or("");
                let before: String = line_text
                    .chars()
                    .take(position.character as usize)
                    .collect();
                let start_col = before
                    .rfind('[')
                    .map(|i| before[..i].chars().count() as u32)
                    .unwrap_or(position.character.saturating_sub(1));
                let closes = line_text
                    .chars()
                    .nth(position.character as usize)
                    .is_some_and(|c| c == ']');
                let end = Position {
                    line: position.line,
                    character: position.character + u32::from(closes),
                };
                // Under a status line, `[Asserts]` is what people want: it stays selected
                // over snippets that also match the typed letters.
                let above: Vec<&str> = content.lines().take(position.line as usize).collect();
                let in_response = above
                    .iter()
                    .rev()
                    .take_while(|l| !is_http_method_line(l.trim()))
                    .any(|l| l.trim_start().starts_with("HTTP"));
                for (section, desc) in REQUEST_SECTIONS.iter().chain(RESPONSE_SECTIONS.iter()) {
                    items.push(CompletionItem {
                        label: section.to_string(),
                        kind: Some(CompletionItemKind::MODULE),
                        detail: Some(desc.to_string()),
                        sort_text: Some(format!("0{section}")),
                        preselect: (in_response && *section == "[Asserts]").then_some(true),
                        filter_text: Some(section.to_string()),
                        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                            range: Range {
                                start: Position {
                                    line: position.line,
                                    character: start_col,
                                },
                                end,
                            },
                            new_text: section.to_string(),
                        })),
                        ..Default::default()
                    });
                }
            }

            CompletionContext::HttpStatus => {
                // Status codes first
                for (code, name, desc) in HTTP_STATUS_CODES {
                    items.push(CompletionItem {
                        label: format!("{}", code),
                        kind: Some(CompletionItemKind::VALUE),
                        detail: Some(name.to_string()),
                        documentation: Some(Documentation::String(desc.to_string())),
                        sort_text: Some(format!("0{:03}", code)), // Status codes first
                        ..Default::default()
                    });
                }
                // Wildcard
                items.push(CompletionItem {
                    label: "*".to_string(),
                    kind: Some(CompletionItemKind::VALUE),
                    detail: Some("Any status code".to_string()),
                    documentation: Some(Documentation::String(
                        "Match any HTTP status code".to_string(),
                    )),
                    sort_text: Some("0000".to_string()),
                    ..Default::default()
                });
                // Also offer HTTP versions (user can choose HTTP/1.1 200 style)
                for version in &["HTTP/1.0", "HTTP/1.1", "HTTP/2", "HTTP/3"] {
                    items.push(CompletionItem {
                        label: version.to_string(),
                        kind: Some(CompletionItemKind::CONSTANT),
                        detail: Some("HTTP version (replace HTTP)".to_string()),
                        documentation: Some(Documentation::String(format!(
                            "Use {} followed by status code",
                            version
                        ))),
                        sort_text: Some(format!("1{}", version)), // After status codes
                        ..Default::default()
                    });
                }
            }

            CompletionContext::AfterRequest => {
                // After a request line, show headers, body options, and request sections

                // Generic JSON body option
                items.push(CompletionItem {
                    label: "{...}".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("JSON body".to_string()),
                    insert_text: Some("{\n  \"${1:key}\": \"${2:value}\"\n}".to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    sort_text: Some("!1".to_string()),
                    ..Default::default()
                });

                // XML body option
                items.push(CompletionItem {
                    label: "<...>".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("XML body".to_string()),
                    insert_text: Some("<${1:root}>\n  $0\n</${1:root}>".to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    sort_text: Some("!2".to_string()),
                    ..Default::default()
                });

                // Common headers (sorted by priority)
                for (header, desc, example, priority) in COMMON_HEADERS {
                    items.push(CompletionItem {
                        label: header.to_string(),
                        kind: Some(CompletionItemKind::FIELD),
                        detail: Some(desc.to_string()),
                        documentation: Some(Documentation::String(example.to_string())),
                        insert_text: Some(format!("{}: ", header)),
                        sort_text: Some(format!("0{}{}", priority, header)), // Headers by priority
                        // Trigger completion after inserting header
                        command: Some(Command {
                            title: "Trigger completion".to_string(),
                            command: "editor.action.triggerSuggest".to_string(),
                            arguments: None,
                        }),
                        ..Default::default()
                    });
                }

                // Request sections
                for (section, desc) in REQUEST_SECTIONS {
                    items.push(CompletionItem {
                        label: section.to_string(),
                        kind: Some(CompletionItemKind::MODULE),
                        detail: Some(desc.to_string()),
                        sort_text: Some(format!("1{}", section)), // Sections after headers
                        ..Default::default()
                    });
                }

                // Body type keywords
                let body_types = [
                    ("file,", "File body content", "file,${1:path};"),
                    ("base64,", "Base64 encoded body", "base64,${1:SGVsbG8=};"),
                    ("hex,", "Hex encoded body", "hex,${1:content};"),
                ];
                for (keyword, desc, snippet) in body_types {
                    items.push(CompletionItem {
                        label: keyword.to_string(),
                        kind: Some(CompletionItemKind::KEYWORD),
                        detail: Some(desc.to_string()),
                        insert_text: Some(snippet.to_string()),
                        insert_text_format: Some(InsertTextFormat::SNIPPET),
                        sort_text: Some(format!("1z{}", keyword)), // After sections, before HTTP
                        ..Default::default()
                    });
                }

                // HTTP response to end request
                items.push(CompletionItem {
                    label: "HTTP".to_string(),
                    kind: Some(CompletionItemKind::KEYWORD),
                    detail: Some("Start response assertions".to_string()),
                    insert_text: Some("HTTP ".to_string()),
                    sort_text: Some("2HTTP".to_string()), // HTTP last
                    ..Default::default()
                });
            }

            CompletionContext::AfterResponse => {
                // After HTTP response line, show response sections or new request
                // Response sections first
                for (section, desc) in RESPONSE_SECTIONS {
                    items.push(CompletionItem {
                        label: section.to_string(),
                        kind: Some(CompletionItemKind::MODULE),
                        detail: Some(desc.to_string()),
                        sort_text: Some(format!("0{}", section)),
                        ..Default::default()
                    });
                }

                // Then HTTP methods for new request
                for method in HTTP_METHODS {
                    items.push(CompletionItem {
                        label: method.to_string(),
                        kind: Some(CompletionItemKind::KEYWORD),
                        detail: Some("Start new request".to_string()),
                        insert_text: Some(format!("{} ", method)),
                        sort_text: Some(format!("1{}", method)),
                        ..Default::default()
                    });
                }

                // Snippets for new requests
                for (trigger, label, snippet, doc) in SNIPPETS {
                    if trigger.starts_with("get")
                        || trigger.starts_with("post")
                        || trigger.starts_with("put")
                        || trigger.starts_with("patch")
                        || trigger.starts_with("delete")
                        || trigger.starts_with("example")
                    {
                        items.push(CompletionItem {
                            label: format!("snippet: {}", trigger),
                            kind: Some(CompletionItemKind::SNIPPET),
                            detail: Some(label.to_string()),
                            documentation: Some(Documentation::String(doc.to_string())),
                            insert_text: Some(snippet.to_string()),
                            insert_text_format: Some(InsertTextFormat::SNIPPET),
                            sort_text: Some(format!("2{}", trigger)),
                            ..Default::default()
                        });
                    }
                }
            }

            CompletionContext::InAsserts
            | CompletionContext::AfterQuery
            | CompletionContext::InCaptures
            | CompletionContext::InOptions => {
                // Read the line token by token: what comes next depends on what is there.
                let line = content.lines().nth(position.line as usize).unwrap_or("");
                let col = byte_col(line, position.character);
                items.extend(match context {
                    CompletionContext::InOptions => spec::option_line_items(line, col),
                    CompletionContext::InCaptures => spec::line_items(line, col, true),
                    _ => spec::line_items(line, col, false),
                });
            }

            CompletionContext::InHeaders => {
                // Headers - sorted by priority, trigger completion after all headers
                for (header, desc, example, priority) in COMMON_HEADERS {
                    items.push(CompletionItem {
                        label: header.to_string(),
                        kind: Some(CompletionItemKind::FIELD),
                        detail: Some(desc.to_string()),
                        documentation: Some(Documentation::String(example.to_string())),
                        insert_text: Some(format!("{}: ", header)),
                        sort_text: Some(format!("{}{}", priority, header)),
                        // Trigger completion after inserting header for value suggestions
                        command: Some(Command {
                            title: "Trigger completion".to_string(),
                            command: "editor.action.triggerSuggest".to_string(),
                            arguments: None,
                        }),
                        ..Default::default()
                    });
                }
                // Also include HTTP response options (user might be starting response line)
                items.push(CompletionItem {
                    label: "HTTP".to_string(),
                    kind: Some(CompletionItemKind::KEYWORD),
                    detail: Some("HTTP response (any version)".to_string()),
                    insert_text: Some("HTTP ".to_string()),
                    ..Default::default()
                });
                for version in &["HTTP/1.0", "HTTP/1.1", "HTTP/2", "HTTP/3"] {
                    items.push(CompletionItem {
                        label: version.to_string(),
                        kind: Some(CompletionItemKind::KEYWORD),
                        detail: Some("HTTP response with version".to_string()),
                        insert_text: Some(format!("{} ", version)),
                        ..Default::default()
                    });
                }
                // Request sections (user might want to add a section)
                // Check if line starts with [ to avoid double bracket
                let current_line = content.lines().nth(position.line as usize).unwrap_or("");
                let trimmed_line = current_line.trim_start();
                let starts_with_bracket = trimmed_line.starts_with('[');
                let bracket_col = if starts_with_bracket {
                    current_line.find('[').unwrap_or(0) as u32
                } else {
                    position.character
                };

                for (section, desc) in REQUEST_SECTIONS {
                    let item = if starts_with_bracket {
                        CompletionItem {
                            label: section.to_string(),
                            kind: Some(CompletionItemKind::MODULE),
                            detail: Some(desc.to_string()),
                            text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                                range: Range {
                                    start: Position {
                                        line: position.line,
                                        character: bracket_col,
                                    },
                                    end: position,
                                },
                                new_text: section.to_string(),
                            })),
                            ..Default::default()
                        }
                    } else {
                        CompletionItem {
                            label: section.to_string(),
                            kind: Some(CompletionItemKind::MODULE),
                            detail: Some(desc.to_string()),
                            ..Default::default()
                        }
                    };
                    items.push(item);
                }
            }

            CompletionContext::ContentTypeValue => {
                for (content_type, desc) in CONTENT_TYPES {
                    items.push(CompletionItem {
                        label: content_type.to_string(),
                        kind: Some(CompletionItemKind::VALUE),
                        detail: Some(desc.to_string()),
                        ..Default::default()
                    });
                }
            }

            CompletionContext::AcceptEncodingValue => {
                for (encoding, desc) in ACCEPT_ENCODINGS {
                    items.push(CompletionItem {
                        label: encoding.to_string(),
                        kind: Some(CompletionItemKind::VALUE),
                        detail: Some(desc.to_string()),
                        ..Default::default()
                    });
                }
            }

            CompletionContext::CacheControlValue => {
                for (directive, desc) in CACHE_CONTROLS {
                    items.push(CompletionItem {
                        label: directive.to_string(),
                        kind: Some(CompletionItemKind::VALUE),
                        detail: Some(desc.to_string()),
                        ..Default::default()
                    });
                }
            }

            CompletionContext::AuthorizationValue => {
                for (scheme, desc) in AUTH_SCHEMES {
                    items.push(CompletionItem {
                        label: scheme.to_string(),
                        kind: Some(CompletionItemKind::VALUE),
                        detail: Some(desc.to_string()),
                        ..Default::default()
                    });
                }
            }

            CompletionContext::ConnectionValue => {
                for (value, desc) in CONNECTION_VALUES {
                    items.push(CompletionItem {
                        label: value.to_string(),
                        kind: Some(CompletionItemKind::VALUE),
                        detail: Some(desc.to_string()),
                        ..Default::default()
                    });
                }
            }

            CompletionContext::AcceptLanguageValue => {
                for (lang, desc) in ACCEPT_LANGUAGES {
                    items.push(CompletionItem {
                        label: lang.to_string(),
                        kind: Some(CompletionItemKind::VALUE),
                        detail: Some(desc.to_string()),
                        ..Default::default()
                    });
                }
            }

            CompletionContext::ContentDispositionValue => {
                for (disposition, desc) in CONTENT_DISPOSITIONS {
                    items.push(CompletionItem {
                        label: disposition.to_string(),
                        kind: Some(CompletionItemKind::VALUE),
                        detail: Some(desc.to_string()),
                        ..Default::default()
                    });
                }
            }

            CompletionContext::CookieAttribute => {
                for (attr, desc) in COOKIE_ATTRIBUTES {
                    items.push(CompletionItem {
                        label: attr.to_string(),
                        kind: Some(CompletionItemKind::PROPERTY),
                        detail: Some(desc.to_string()),
                        ..Default::default()
                    });
                }
            }

            CompletionContext::CertificateAttribute => {
                for (attr, desc) in CERTIFICATE_ATTRIBUTES {
                    items.push(CompletionItem {
                        label: format!("\"{}\"", attr),
                        kind: Some(CompletionItemKind::PROPERTY),
                        detail: Some(desc.to_string()),
                        ..Default::default()
                    });
                }
            }

            CompletionContext::VariableAfterSingleBrace => {
                let start_col = position.character.saturating_sub(1);
                let vars = self.get_variables(uri).await;

                // Template functions
                for f in spec::FUNCTIONS {
                    let func = f.name;
                    items.push(CompletionItem {
                        label: func.to_string(),
                        kind: Some(CompletionItemKind::FUNCTION),
                        detail: Some(f.summary.to_string()),
                        documentation: Some(Documentation::MarkupContent(MarkupContent {
                            kind: MarkupKind::Markdown,
                            value: spec::function_markdown(f),
                        })),
                        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                            range: Range {
                                start: Position {
                                    line: position.line,
                                    character: start_col,
                                },
                                end: position,
                            },
                            new_text: format!("{{{{{}}}}}", func),
                        })),
                        ..Default::default()
                    });
                }

                for (name, var_loc) in vars.iter() {
                    items.push(CompletionItem {
                        label: name.clone(),
                        kind: Some(CompletionItemKind::VARIABLE),
                        detail: Some(Self::format_var_detail(var_loc)),
                        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                            range: Range {
                                start: Position {
                                    line: position.line,
                                    character: start_col,
                                },
                                end: position,
                            },
                            new_text: format!("{{{{{}}}}}", name),
                        })),
                        ..Default::default()
                    });
                }
            }

            CompletionContext::VariableAfterDoubleBrace => {
                let start_col = position.character.saturating_sub(2);
                let vars = self.get_variables(uri).await;

                // Template functions
                for f in spec::FUNCTIONS {
                    let func = f.name;
                    items.push(CompletionItem {
                        label: func.to_string(),
                        kind: Some(CompletionItemKind::FUNCTION),
                        detail: Some(f.summary.to_string()),
                        documentation: Some(Documentation::MarkupContent(MarkupContent {
                            kind: MarkupKind::Markdown,
                            value: spec::function_markdown(f),
                        })),
                        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                            range: Range {
                                start: Position {
                                    line: position.line,
                                    character: start_col,
                                },
                                end: position,
                            },
                            new_text: format!("{{{{{}}}}}", func),
                        })),
                        ..Default::default()
                    });
                }

                for (name, var_loc) in vars.iter() {
                    items.push(CompletionItem {
                        label: name.clone(),
                        kind: Some(CompletionItemKind::VARIABLE),
                        detail: Some(Self::format_var_detail(var_loc)),
                        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                            range: Range {
                                start: Position {
                                    line: position.line,
                                    character: start_col,
                                },
                                end: position,
                            },
                            new_text: format!("{{{{{}}}}}", name),
                        })),
                        ..Default::default()
                    });
                }
            }

            CompletionContext::InQueryParams
            | CompletionContext::InFormParams
            | CompletionContext::InMultipart
            | CompletionContext::InBasicAuth
            | CompletionContext::InCookies => {
                // Form and multipart fields from a schema for the request's URL.
                let multipart = matches!(context, CompletionContext::InMultipart);
                if matches!(
                    context,
                    CompletionContext::InFormParams | CompletionContext::InMultipart
                ) {
                    let lines: Vec<&str> = content.lines().collect();
                    items.extend(self.form_field_completions(uri, &lines, position, multipart));
                }
                if matches!(context, CompletionContext::InQueryParams) {
                    let lines: Vec<&str> = content.lines().collect();
                    items.extend(self.query_param_completions(uri, &lines, position));
                }
                // Variables for these sections
                let vars = self.get_variables(uri).await;
                for (name, var_loc) in vars.iter() {
                    items.push(CompletionItem {
                        label: format!("{{{{{}}}}}", name),
                        kind: Some(CompletionItemKind::VARIABLE),
                        detail: Some(Self::format_var_detail(var_loc)),
                        ..Default::default()
                    });
                }
            }

            // base64, and hex, take inline bytes: nothing to suggest.
            CompletionContext::InlineBytes => {}

            CompletionContext::FileBody => {
                // Show files that can be used as body content, relative to where Hurl
                // resolves them.
                if let Some(workspace_root) = self.file_root_for(uri) {
                    for path_str in body_file_candidates(&workspace_root) {
                        items.push(CompletionItem {
                            label: path_str.clone(),
                            kind: Some(CompletionItemKind::FILE),
                            detail: Some("File body".to_string()),
                            insert_text: Some(format!("{};", path_str)),
                            ..Default::default()
                        });
                    }
                }

                // With no files to offer, show the syntax with example names.
                if items.is_empty() {
                    let suggestions = [
                        ("data.json", "JSON file body"),
                        ("request.xml", "XML file body"),
                        ("payload.bin", "Binary file body"),
                        ("body.txt", "Text file body"),
                    ];

                    for (name, desc) in suggestions {
                        items.push(CompletionItem {
                            label: name.to_string(),
                            kind: Some(CompletionItemKind::FILE),
                            detail: Some(desc.to_string()),
                            insert_text: Some(format!("{};", name)),
                            ..Default::default()
                        });
                    }
                }
            }

            CompletionContext::JsonBody => {
                let lines: Vec<&str> = content.lines().collect();
                let mut has_schema = false;

                // Back up over any quotes before cursor, and consume any quote after cursor
                let current_line = lines.get(position.line as usize).copied().unwrap_or("");
                let col = byte_col(current_line, position.character);
                let bytes = current_line.as_bytes();
                let mut sc = col;
                while sc > 0 && bytes.get(sc - 1) == Some(&b'"') {
                    sc -= 1;
                }
                let start_col = utf16_col(current_line, sc);
                let end_col = if bytes.get(col) == Some(&b'"') {
                    position.character + 1
                } else {
                    position.character
                };

                // Check if cursor is in a value position (after "key":)
                // If so, skip schema property key suggestions and offer value completions instead
                let text_before = &current_line[..col];
                let value_context = JSON_PROP_KEY_RE
                    .captures(text_before)
                    .and_then(|caps| caps.get(1).map(|m| m.as_str().to_string()));
                let in_value_position = value_context.is_some();

                // Check if user already typed an opening quote for the value
                // (text after the colon, trimmed, starts with `"`)
                let value_has_quote = if in_value_position {
                    if let Some(colon_pos) = text_before.rfind(':') {
                        text_before[colon_pos + 1..].trim_start().starts_with('"')
                    } else {
                        false
                    }
                } else {
                    false
                };

                // Scan existing body to find already-defined property keys
                let defined_keys = self.find_defined_json_keys(&lines, position.line as usize);

                // Try to find a matching schema for the current request URL
                if let Some(workspace_root) = self.get_workspace_root(uri) {
                    let root_key = workspace_root.to_string_lossy().to_string();
                    let schemas = self
                        .schemas
                        .entry(root_key.clone())
                        .or_insert_with(|| self.load_schemas(&workspace_root));

                    let type_defaults_ref = schemas.type_defaults.as_ref();

                    if let Some(entry_url) =
                        self.find_current_entry_url(&lines, position.line as usize)
                    {
                        let entry_method =
                            find_current_entry_method(&lines, position.line as usize);
                        if let Some(schema) = self.find_schema(
                            &schemas.request_schemas,
                            &entry_url,
                            Some("application/json"),
                            entry_method.as_deref(),
                        ) {
                            has_schema = true;

                            let schema_name = schema
                                .path
                                .file_stem()
                                .map(|s| {
                                    let name = s.to_string_lossy().to_string();
                                    name.trim_end_matches(".schema").to_string()
                                })
                                .unwrap_or_else(|| "schema".to_string());

                            if let Some(ref current_key) = value_context {
                                // Value position: offer value completions for this property
                                if let Some(props) = schema
                                    .schema_json
                                    .get("properties")
                                    .and_then(|v| v.as_object())
                                {
                                    if let Some(prop_schema) = props.get(current_key.as_str()) {
                                        // When user already typed `"`, don't back up over it —
                                        // insert unquoted text after it. When no quote, use start_col
                                        // which may include the full replacement.
                                        let end_pos = Position {
                                            line: position.line,
                                            character: end_col,
                                        };
                                        let value_edit_range = Range {
                                            start: position,
                                            end: end_pos,
                                        };
                                        let value_replace_range = Range {
                                            start: Position {
                                                line: position.line,
                                                character: start_col,
                                            },
                                            end: end_pos,
                                        };

                                        // Helper: convert a schema value to (label, insert) pair,
                                        // stripping outer quotes when user already typed one.
                                        let fmt_val =
                                            |val: &serde_json::Value| -> Option<(String, String)> {
                                                match val {
                                                    serde_json::Value::String(s) => {
                                                        if value_has_quote {
                                                            Some((s.clone(), s.clone()))
                                                        } else {
                                                            Some((
                                                                format!("\"{}\"", s),
                                                                format!("\"{}\"", s),
                                                            ))
                                                        }
                                                    }
                                                    serde_json::Value::Number(n) => {
                                                        if value_has_quote {
                                                            None
                                                        } else {
                                                            Some((n.to_string(), n.to_string()))
                                                        }
                                                    }
                                                    serde_json::Value::Bool(b) => {
                                                        if value_has_quote {
                                                            None
                                                        } else {
                                                            Some((b.to_string(), b.to_string()))
                                                        }
                                                    }
                                                    serde_json::Value::Null => {
                                                        if value_has_quote {
                                                            None
                                                        } else {
                                                            Some((
                                                                "null".to_string(),
                                                                "null".to_string(),
                                                            ))
                                                        }
                                                    }
                                                    _ => None,
                                                }
                                            };

                                        let edit_range = if value_has_quote {
                                            value_edit_range
                                        } else {
                                            value_replace_range
                                        };

                                        // Enum values: offer each as a separate completion
                                        if let Some(enum_values) =
                                            prop_schema.get("enum").and_then(|v| v.as_array())
                                        {
                                            for (i, val) in enum_values.iter().enumerate() {
                                                if let Some((label, insert)) = fmt_val(val) {
                                                    items.push(CompletionItem {
                                                        label,
                                                        kind: Some(CompletionItemKind::ENUM_MEMBER),
                                                        detail: Some(format!(
                                                            "enum value — {}",
                                                            schema_name
                                                        )),
                                                        text_edit: Some(CompletionTextEdit::Edit(
                                                            TextEdit {
                                                                range: edit_range,
                                                                new_text: insert,
                                                            },
                                                        )),
                                                        sort_text: Some(format!("!{}", i)),
                                                        ..Default::default()
                                                    });
                                                }
                                            }
                                        }

                                        // Const value
                                        if let Some(const_val) = prop_schema.get("const") {
                                            if let Some((label, insert)) = fmt_val(const_val) {
                                                items.push(CompletionItem {
                                                    label,
                                                    kind: Some(CompletionItemKind::CONSTANT),
                                                    detail: Some(format!(
                                                        "const — {}",
                                                        schema_name
                                                    )),
                                                    text_edit: Some(CompletionTextEdit::Edit(
                                                        TextEdit {
                                                            range: edit_range,
                                                            new_text: insert,
                                                        },
                                                    )),
                                                    sort_text: Some("!0".to_string()),
                                                    ..Default::default()
                                                });
                                            }
                                        }

                                        // Default value
                                        if let Some(default_val) = prop_schema.get("default") {
                                            if let Some((label, insert)) = fmt_val(default_val) {
                                                items.push(CompletionItem {
                                                    label,
                                                    kind: Some(CompletionItemKind::VALUE),
                                                    detail: Some(format!(
                                                        "default — {}",
                                                        schema_name
                                                    )),
                                                    text_edit: Some(CompletionTextEdit::Edit(
                                                        TextEdit {
                                                            range: edit_range,
                                                            new_text: insert,
                                                        },
                                                    )),
                                                    sort_text: Some("!0".to_string()),
                                                    ..Default::default()
                                                });
                                            }
                                        }

                                        // Example value
                                        if let Some(example_val) = prop_schema.get("example") {
                                            if let Some((label, insert)) = fmt_val(example_val) {
                                                items.push(CompletionItem {
                                                    label,
                                                    kind: Some(CompletionItemKind::VALUE),
                                                    detail: Some(format!(
                                                        "example — {}",
                                                        schema_name
                                                    )),
                                                    text_edit: Some(CompletionTextEdit::Edit(
                                                        TextEdit {
                                                            range: edit_range,
                                                            new_text: insert,
                                                        },
                                                    )),
                                                    sort_text: Some("!1".to_string()),
                                                    ..Default::default()
                                                });
                                            }
                                        }

                                        // Format-based defaults (only if no example/default/enum/const)
                                        let has_specific = prop_schema.get("enum").is_some()
                                            || prop_schema.get("const").is_some()
                                            || prop_schema.get("default").is_some()
                                            || prop_schema.get("example").is_some();

                                        if !has_specific {
                                            let prop_type =
                                                prop_schema.get("type").and_then(|v| v.as_str());
                                            let format =
                                                prop_schema.get("format").and_then(|v| v.as_str());

                                            if let Some(val) = lookup_type_default(
                                                type_defaults_ref,
                                                prop_type.unwrap_or(""),
                                                format,
                                            ) {
                                                if let Some((label, insert)) = fmt_val(val) {
                                                    let detail_str = if let Some(f) = format {
                                                        format!("{} default — {}", f, schema_name)
                                                    } else {
                                                        format!(
                                                            "{} default — {}",
                                                            prop_type.unwrap_or("type"),
                                                            schema_name
                                                        )
                                                    };
                                                    items.push(CompletionItem {
                                                        label,
                                                        kind: Some(CompletionItemKind::VALUE),
                                                        detail: Some(detail_str),
                                                        text_edit: Some(CompletionTextEdit::Edit(
                                                            TextEdit {
                                                                range: edit_range,
                                                                new_text: insert,
                                                            },
                                                        )),
                                                        sort_text: Some("!2".to_string()),
                                                        ..Default::default()
                                                    });
                                                }
                                            }
                                        }
                                    }
                                }
                            } else {
                                // Key position: offer individual properties not yet defined
                                if let Some(props) = schema
                                    .schema_json
                                    .get("properties")
                                    .and_then(|v| v.as_object())
                                {
                                    let required: Vec<&str> = schema
                                        .schema_json
                                        .get("required")
                                        .and_then(|v| v.as_array())
                                        .map(|arr| arr.iter().filter_map(|v| v.as_str()).collect())
                                        .unwrap_or_default();

                                    for (prop_name, prop_schema) in props {
                                        // A key is written once, whatever its type.
                                        if defined_keys.iter().any(|k| k == prop_name) {
                                            continue;
                                        }

                                        let is_required = required.contains(&prop_name.as_str());
                                        let prop_type = prop_schema
                                            .get("type")
                                            .and_then(|v| v.as_str())
                                            .unwrap_or("any");

                                        // Generate insert text based on enforced values
                                        let (insert_text, insert_format) =
                                            if let Some(enum_values) =
                                                prop_schema.get("enum").and_then(|v| v.as_array())
                                            {
                                                let choices: Vec<String> = enum_values
                                                    .iter()
                                                    .filter_map(|v| match v {
                                                        serde_json::Value::String(s) => {
                                                            Some(format!("\"{}\"", s))
                                                        }
                                                        serde_json::Value::Number(n) => {
                                                            Some(n.to_string())
                                                        }
                                                        serde_json::Value::Bool(b) => {
                                                            Some(b.to_string())
                                                        }
                                                        serde_json::Value::Null => {
                                                            Some("null".to_string())
                                                        }
                                                        _ => None,
                                                    })
                                                    .collect();
                                                if choices.len() == 1 {
                                                    (
                                                        format!(
                                                            "\"{}\": {}",
                                                            prop_name, choices[0]
                                                        ),
                                                        InsertTextFormat::PLAIN_TEXT,
                                                    )
                                                } else {
                                                    (
                                                        format!(
                                                            "\"{}\": {}",
                                                            prop_name,
                                                            enum_choice(1, enum_values)
                                                                .unwrap_or_default()
                                                        ),
                                                        InsertTextFormat::SNIPPET,
                                                    )
                                                }
                                            } else if let Some(const_val) = prop_schema.get("const")
                                            {
                                                let val_str = match const_val {
                                                    serde_json::Value::String(s) => {
                                                        format!("\"{}\"", s)
                                                    }
                                                    other => other.to_string(),
                                                };
                                                (
                                                    format!("\"{}\": {}", prop_name, val_str),
                                                    InsertTextFormat::PLAIN_TEXT,
                                                )
                                            } else if let Some(default) = prop_schema.get("default")
                                            {
                                                let val_str = match default {
                                                    serde_json::Value::String(s) => {
                                                        format!("\"${{1:{}}}\"", s)
                                                    }
                                                    serde_json::Value::Number(n) => {
                                                        format!("${{1:{}}}", n)
                                                    }
                                                    serde_json::Value::Bool(b) => {
                                                        format!("${{1:{}}}", b)
                                                    }
                                                    serde_json::Value::Null => "null".to_string(),
                                                    _ => "$0".to_string(),
                                                };
                                                (
                                                    format!("\"{}\": {}", prop_name, val_str),
                                                    InsertTextFormat::SNIPPET,
                                                )
                                            } else if let Some(example) = prop_schema.get("example")
                                            {
                                                let val_str = match example {
                                                    serde_json::Value::String(s) => {
                                                        format!("\"${{1:{}}}\"", s)
                                                    }
                                                    serde_json::Value::Number(n) => {
                                                        format!("${{1:{}}}", n)
                                                    }
                                                    serde_json::Value::Bool(b) => {
                                                        format!("${{1:{}}}", b)
                                                    }
                                                    serde_json::Value::Null => "null".to_string(),
                                                    _ => "$0".to_string(),
                                                };
                                                (
                                                    format!("\"{}\": {}", prop_name, val_str),
                                                    InsertTextFormat::SNIPPET,
                                                )
                                            } else if let Some(val) = lookup_type_default(
                                                type_defaults_ref,
                                                prop_type,
                                                prop_schema.get("format").and_then(|v| v.as_str()),
                                            ) {
                                                let val_str = match val {
                                                    serde_json::Value::String(s) => {
                                                        format!("\"${{1:{}}}\"", s)
                                                    }
                                                    serde_json::Value::Number(n) => {
                                                        format!("${{1:{}}}", n)
                                                    }
                                                    serde_json::Value::Bool(b) => {
                                                        format!("${{1:{}}}", b)
                                                    }
                                                    _ => "$0".to_string(),
                                                };
                                                (
                                                    format!("\"{}\": {}", prop_name, val_str),
                                                    InsertTextFormat::SNIPPET,
                                                )
                                            } else {
                                                // No defaults — use type-appropriate placeholder
                                                let val_str = match prop_type {
                                                    "string" => "\"$1\"".to_string(),
                                                    "integer" | "number" => {
                                                        let min = prop_schema
                                                            .get("minimum")
                                                            .and_then(|v| v.as_i64())
                                                            .unwrap_or(0);
                                                        format!("${{1:{}}}", min)
                                                    }
                                                    "boolean" => "${1:true}".to_string(),
                                                    "array" => "[$1]".to_string(),
                                                    "object" => "{$1}".to_string(),
                                                    _ => "$0".to_string(),
                                                };
                                                (
                                                    format!("\"{}\": {}", prop_name, val_str),
                                                    InsertTextFormat::SNIPPET,
                                                )
                                            };

                                        let label = if is_required {
                                            format!("\"{}\"* ({})", prop_name, prop_type)
                                        } else {
                                            format!("\"{}\" ({})", prop_name, prop_type)
                                        };

                                        items.push(CompletionItem {
                                            label,
                                            kind: Some(CompletionItemKind::PROPERTY),
                                            detail: Some(build_schema_detail_summary(
                                                prop_schema,
                                                &schema_name,
                                            )),
                                            documentation: Some(Documentation::MarkupContent(
                                                MarkupContent {
                                                    kind: MarkupKind::Markdown,
                                                    value: build_schema_property_docs(
                                                        prop_name,
                                                        prop_schema,
                                                        &schema_name,
                                                        is_required,
                                                    ),
                                                },
                                            )),
                                            text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                                                range: Range {
                                                    start: Position {
                                                        line: position.line,
                                                        character: start_col,
                                                    },
                                                    end: Position {
                                                        line: position.line,
                                                        character: end_col,
                                                    },
                                                },
                                                new_text: insert_text,
                                            })),
                                            insert_text_format: Some(insert_format),
                                            sort_text: Some(if is_required {
                                                "!1".to_string()
                                            } else {
                                                "!2".to_string()
                                            }),
                                            ..Default::default()
                                        });
                                    }
                                }
                            }
                        }
                    }
                }

                // Generic JSON structure completions - ONLY if no schema matched and in key position
                if !has_schema && !in_value_position {
                    let generic_edit_range = Range {
                        start: Position {
                            line: position.line,
                            character: start_col,
                        },
                        end: Position {
                            line: position.line,
                            character: end_col,
                        },
                    };
                    items.push(CompletionItem {
                        label: "\"key\": \"value\"".to_string(),
                        kind: Some(CompletionItemKind::SNIPPET),
                        detail: Some("String property".to_string()),
                        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                            range: generic_edit_range,
                            new_text: "\"${1:key}\": \"${2:value}\"".to_string(),
                        })),
                        insert_text_format: Some(InsertTextFormat::SNIPPET),
                        ..Default::default()
                    });
                    items.push(CompletionItem {
                        label: "\"key\": {}".to_string(),
                        kind: Some(CompletionItemKind::SNIPPET),
                        detail: Some("Object property".to_string()),
                        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                            range: generic_edit_range,
                            new_text: "\"${1:key}\": {\n  $0\n}".to_string(),
                        })),
                        insert_text_format: Some(InsertTextFormat::SNIPPET),
                        ..Default::default()
                    });
                    items.push(CompletionItem {
                        label: "\"key\": []".to_string(),
                        kind: Some(CompletionItemKind::SNIPPET),
                        detail: Some("Array property".to_string()),
                        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                            range: generic_edit_range,
                            new_text: "\"${1:key}\": [$0]".to_string(),
                        })),
                        insert_text_format: Some(InsertTextFormat::SNIPPET),
                        ..Default::default()
                    });
                    items.push(CompletionItem {
                        label: "\"key\": 0".to_string(),
                        kind: Some(CompletionItemKind::SNIPPET),
                        detail: Some("Number property".to_string()),
                        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                            range: generic_edit_range,
                            new_text: "\"${1:key}\": ${2:0}".to_string(),
                        })),
                        insert_text_format: Some(InsertTextFormat::SNIPPET),
                        ..Default::default()
                    });
                    items.push(CompletionItem {
                        label: "\"key\": true".to_string(),
                        kind: Some(CompletionItemKind::SNIPPET),
                        detail: Some("Boolean property".to_string()),
                        text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                            range: generic_edit_range,
                            new_text: "\"${1:key}\": ${2|true,false|}".to_string(),
                        })),
                        insert_text_format: Some(InsertTextFormat::SNIPPET),
                        ..Default::default()
                    });
                }
            }

            CompletionContext::JsonBodyStart => {
                // User just typed `{` - offer full schema snippets
                let lines: Vec<&str> = content.lines().collect();

                if let Some(workspace_root) = self.get_workspace_root(uri) {
                    let root_key = workspace_root.to_string_lossy().to_string();
                    let schemas = self
                        .schemas
                        .entry(root_key.clone())
                        .or_insert_with(|| self.load_schemas(&workspace_root));

                    let type_defaults_ref = schemas.type_defaults.as_ref();

                    if let Some(entry_url) =
                        self.find_current_entry_url(&lines, position.line as usize)
                    {
                        let entry_method =
                            find_current_entry_method(&lines, position.line as usize);
                        if let Some(schema) = self.find_schema(
                            &schemas.request_schemas,
                            &entry_url,
                            Some("application/json"),
                            entry_method.as_deref(),
                        ) {
                            let schema_name = schema
                                .path
                                .file_name()
                                .map(|s| {
                                    let name = s.to_string_lossy().to_string();
                                    name.trim_end_matches(".schema.json")
                                        .trim_end_matches(".json")
                                        .to_string()
                                })
                                .unwrap_or_else(|| "schema".to_string());

                            // Get relative path for display
                            let display_path = schema
                                .path
                                .strip_prefix(&workspace_root)
                                .unwrap_or(&schema.path)
                                .display()
                                .to_string();

                            // Generate full body snippet with braces (replaces the `{` user typed)
                            let snippet = schema.generate_snippet(type_defaults_ref);

                            items.push(CompletionItem {
                                label: format!("{{...}} JSON {} ({})", schema_name, display_path),
                                kind: Some(CompletionItemKind::SNIPPET),
                                detail: Some("Insert full JSON body from schema".to_string()),
                                documentation: Some(Documentation::String(
                                    schema.generate_example_json(type_defaults_ref),
                                )),
                                insert_text: Some(snippet),
                                insert_text_format: Some(InsertTextFormat::SNIPPET),
                                // Replace the `{` the user typed, and the `}` the
                                // editor auto-closed after it
                                text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                                    range: Range {
                                        start: Position {
                                            line: position.line,
                                            character: 0,
                                        },
                                        end: json_body_start_end(
                                            lines
                                                .get(position.line as usize)
                                                .copied()
                                                .unwrap_or(""),
                                            position,
                                        ),
                                    },
                                    new_text: schema.generate_snippet(type_defaults_ref),
                                })),
                                sort_text: Some("!0".to_string()),
                                preselect: Some(true),
                                ..Default::default()
                            });
                        }
                    }
                }

                // No schema match: return nothing, let the editor's auto-pair handle {}
            }

            CompletionContext::XmlBody => {
                // XML structure completions
                items.push(CompletionItem {
                    label: "<element></element>".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("XML element".to_string()),
                    insert_text: Some("<${1:element}>$0</${1:element}>".to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    ..Default::default()
                });
                items.push(CompletionItem {
                    label: "<element />".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("Self-closing element".to_string()),
                    insert_text: Some("<${1:element} />".to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    ..Default::default()
                });
                items.push(CompletionItem {
                    label: "<element attr=\"\">".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("Element with attribute".to_string()),
                    insert_text: Some(
                        "<${1:element} ${2:attr}=\"${3:value}\">$0</${1:element}>".to_string(),
                    ),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    ..Default::default()
                });
                items.push(CompletionItem {
                    label: "<!-- comment -->".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("XML comment".to_string()),
                    insert_text: Some("<!-- $0 -->".to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    ..Default::default()
                });
                items.push(CompletionItem {
                    label: "<![CDATA[]]>".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("CDATA section".to_string()),
                    insert_text: Some("<![CDATA[$0]]>".to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    ..Default::default()
                });
                items.push(CompletionItem {
                    label: "<?xml version=\"1.0\"?>".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("XML declaration".to_string()),
                    insert_text: Some(
                        "<?xml version=\"1.0\" encoding=\"${1:UTF-8}\"?>".to_string(),
                    ),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    ..Default::default()
                });
            }

            CompletionContext::XmlBodyStart => {
                // User just typed `<` - offer XML body snippets
                items.push(CompletionItem {
                    label: "<...> XML element".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("Insert XML element".to_string()),
                    insert_text: Some("<${1:element}>$0</${1:element}>".to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                        range: Range {
                            start: Position {
                                line: position.line,
                                character: 0,
                            },
                            end: position,
                        },
                        new_text: "<${1:element}>$0</${1:element}>".to_string(),
                    })),
                    sort_text: Some("!0".to_string()),
                    preselect: Some(true),
                    ..Default::default()
                });
                items.push(CompletionItem {
                    label: "<?xml ...?> XML declaration".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("Insert XML declaration".to_string()),
                    insert_text: Some("<?xml version=\"1.0\" encoding=\"${1:UTF-8}\"?>\n<${2:root}>$0</${2:root}>".to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                        range: Range {
                            start: Position { line: position.line, character: 0 },
                            end: position,
                        },
                        new_text: "<?xml version=\"1.0\" encoding=\"${1:UTF-8}\"?>\n<${2:root}>$0</${2:root}>".to_string(),
                    })),
                    sort_text: Some("!1".to_string()),
                    ..Default::default()
                });
            }

            CompletionContext::RawStringBody => {
                // Raw string body completions
                items.push(CompletionItem {
                    label: "`text`".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("Raw string (single line)".to_string()),
                    insert_text: Some("`${1:text}`".to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    ..Default::default()
                });
                items.push(CompletionItem {
                    label: "```multiline```".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("Multiline string".to_string()),
                    insert_text: Some("```\n$0\n```".to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    ..Default::default()
                });
                items.push(CompletionItem {
                    label: "```json```".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("Multiline JSON string".to_string()),
                    insert_text: Some("```json\n$0\n```".to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    ..Default::default()
                });
                items.push(CompletionItem {
                    label: "```xml```".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("Multiline XML string".to_string()),
                    insert_text: Some("```xml\n$0\n```".to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    ..Default::default()
                });
                items.push(CompletionItem {
                    label: "```base64```".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("Base64 encoded multiline".to_string()),
                    insert_text: Some("```base64\n$0\n```".to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    ..Default::default()
                });
                items.push(CompletionItem {
                    label: "```hex```".to_string(),
                    kind: Some(CompletionItemKind::SNIPPET),
                    detail: Some("Hex encoded multiline".to_string()),
                    insert_text: Some("```hex\n$0\n```".to_string()),
                    insert_text_format: Some(InsertTextFormat::SNIPPET),
                    ..Default::default()
                });
            }

            CompletionContext::General => {
                // Don't offer completions for {{ at line start (invalid position)
                let current_line = content.lines().nth(position.line as usize).unwrap_or("");
                if !current_line.trim().starts_with("{{") {
                    let vars = self.get_variables(uri).await;
                    for (name, var_loc) in vars.iter() {
                        items.push(CompletionItem {
                            label: format!("{{{{{}}}}}", name),
                            kind: Some(CompletionItemKind::VARIABLE),
                            detail: Some(Self::format_var_detail(var_loc)),
                            ..Default::default()
                        });
                    }
                }
            }
        }

        if items.is_empty() {
            return Ok(None);
        }
        if let Some(line) = content.lines().nth(position.line as usize) {
            fix_variable_edits(line, position, &mut items);
            fix_typed_prefixes(line, position, &mut items);
        }

        Ok(Some(CompletionResponse::Array(items)))
    }
}

/// Params of `hurl/requestSchema`: the request at `line` (0-based) of `uri`.
#[derive(Debug, serde::Deserialize)]
pub struct RequestSchemaParams {
    pub uri: Url,
    pub line: u32,
}

impl HurlLanguageServer {
    /// `hurl/requestSchema`: what the project's schemas say about the request at a line,
    /// for the request form. `form` and `multipart` are the JSON schemas matched by URL and
    /// media type (`name`, `path`, `required`, `properties`); `query` lists the synced
    /// operation's query parameters. Missing parts are null.
    /// Every variable the project sees, as hover and completion resolve them: for each,
    /// all its sources (highest first: index 0 is the value runs use) with their level.
    /// Also the levels themselves, nearest first, and the selected profile. Secrets are
    /// masked. Editors draw their variables view from it (Neovim's `:Hurl variables`).
    pub async fn variables_request(
        &self,
        params: VariablesParams,
    ) -> tower_lsp::jsonrpc::Result<serde_json::Value> {
        let root = PathBuf::from(&params.root);
        let mut chain = inherited_levels(&root);
        chain.push(root.clone());
        let vars = self.load_all_variables(&root);
        let mut names: Vec<&String> = vars.keys().collect();
        names.sort_by_key(|n| n.to_lowercase());
        let kind = |s: &VariableSource| match s {
            VariableSource::System => "system",
            VariableSource::EnvFile => "env",
            VariableSource::EnvCache => "cache",
            VariableSource::HurlConfigFile => "file",
            VariableSource::HurlConfigProfile(_) => "profile",
            VariableSource::SelectedProfile(_) => "selected-profile",
            VariableSource::HurlConfig => "settings",
            VariableSource::HurlConfigSecret => "secret",
            VariableSource::HurlOption => "option",
            VariableSource::HurlCapture => "capture",
        };
        let list: Vec<serde_json::Value> = names
            .into_iter()
            .map(|name| {
                let sources: Vec<serde_json::Value> = vars[name]
                    .all_sources()
                    .iter()
                    .map(|l| {
                        let secret = l.source == VariableSource::HurlConfigSecret;
                        serde_json::json!({
                            "source": l.source.display(),
                            "kind": kind(&l.source),
                            "file": l.uri.to_file_path().ok().map(|p| p.to_string_lossy().to_string()),
                            "fileName": l.file_name,
                            "line": l.line,
                            "value": if secret { "••••••".to_string() } else { l.value.clone() },
                            "secret": secret,
                            "dir": (l.level > 0).then(|| chain.get(l.level - 1)).flatten()
                                .map(|d| d.to_string_lossy().to_string()),
                        })
                    })
                    .collect();
                serde_json::json!({ "name": name, "sources": sources })
            })
            .collect();
        let mut levels: Vec<String> = chain
            .iter()
            .map(|d| d.to_string_lossy().to_string())
            .collect();
        levels.reverse();
        Ok(serde_json::json!({
            "root": params.root,
            "levels": levels,
            "profile": self.active_profiles.get(&root_key(&root)).map(|p| p.clone()),
            "variables": list,
        }))
    }

    pub async fn request_schema(
        &self,
        params: RequestSchemaParams,
    ) -> tower_lsp::jsonrpc::Result<serde_json::Value> {
        let content = match self.documents.get(&params.uri.to_string()) {
            Some(c) => c.clone(),
            None => params
                .uri
                .to_file_path()
                .ok()
                .and_then(|p| std::fs::read_to_string(p).ok())
                .unwrap_or_default(),
        };
        Ok(self.request_schema_for(&params.uri, &content, params.line as usize))
    }

    fn request_schema_for(&self, uri: &Url, content: &str, line: usize) -> serde_json::Value {
        let lines: Vec<&str> = content.lines().collect();
        let (Some(root), Some(url)) = (
            self.get_workspace_root(uri),
            find_current_entry_url(&lines, line.min(lines.len().saturating_sub(1))),
        ) else {
            return serde_json::json!({ "form": null, "multipart": null, "json": null, "query": null });
        };
        let method = find_current_entry_method(&lines, line);
        let root_key = root.to_string_lossy().to_string();
        let schemas = self
            .schemas
            .entry(root_key)
            .or_insert_with(|| self.load_schemas(&root));
        let pick = |media: &str| -> serde_json::Value {
            match self.find_schema(
                &schemas.request_schemas,
                &url,
                Some(media),
                method.as_deref(),
            ) {
                Some(s) => serde_json::json!({
                    "name": payloads::schema_name(&s.path),
                    "path": s.path.to_string_lossy(),
                    "required": s.schema_json.get("required").cloned().unwrap_or(serde_json::json!([])),
                    "additionalProperties": s.schema_json.get("additionalProperties").cloned().unwrap_or(serde_json::Value::Null),
                    "properties": s.schema_json.get("properties").cloned().unwrap_or(serde_json::json!({})),
                }),
                None => serde_json::Value::Null,
            }
        };
        let form = pick("application/x-www-form-urlencoded");
        let multipart = pick("multipart/form-data");
        // A JSON body: the same snippet as typing `{` gives, to insert and Tab through.
        let json = match self.find_schema(
            &schemas.request_schemas,
            &url,
            Some("application/json"),
            method.as_deref(),
        ) {
            Some(s) => serde_json::json!({
                "name": payloads::schema_name(&s.path),
                "path": s.path.to_string_lossy(),
                "snippet": s.generate_snippet(schemas.type_defaults.as_ref()),
            }),
            None => serde_json::Value::Null,
        };
        drop(schemas);
        let ops = query_params::operations(&root);
        let query = method
            .as_deref()
            .and_then(|m| query_params::match_operation(&ops, m, &url))
            .map(|op| {
                serde_json::json!({
                    "operation": op.id,
                    "params": op.query.iter().map(|p| serde_json::json!({
                        "name": p.name,
                        "required": p.required,
                        "schema": p.schema,
                        "description": p.description,
                    })).collect::<Vec<_>>(),
                })
            })
            .unwrap_or(serde_json::Value::Null);
        serde_json::json!({ "form": form, "multipart": multipart, "json": json, "query": query })
    }
}

impl HurlLanguageServer {
    /// Formats hover text for a variable showing precedence information.
    fn format_variable_hover(&self, var_name: &str, var_info: &VariableInfo) -> String {
        let effective = match var_info.effective() {
            Some(e) => e,
            None => return format!("**{}**\n\n_No value found_", var_name),
        };

        let mut hover = String::new();

        // Header with variable name
        hover.push_str(&format!("**{}**\n\n", var_name));

        // Effective value
        if effective.value == "<captured>" {
            hover.push_str("_Captured variable_ (value set at runtime)\n\n");
        } else {
            hover.push_str(&format!("```\n{}\n```\n\n", effective.value));
        }

        // Source info
        hover.push_str(&format!(
            "**Source:** {} (`{}`)\n\n",
            effective.source.display(),
            effective.file_name
        ));

        // Show precedence if there are multiple sources
        let all_sources = var_info.all_sources();
        if all_sources.len() > 1 {
            hover.push_str("---\n\n**Precedence** (highest → lowest):\n\n");

            for (i, loc) in all_sources.iter().enumerate() {
                let value_preview = if loc.value == "<captured>" {
                    "_runtime_".to_string()
                } else if loc.value.len() > 30 {
                    format!("`{}...`", Self::truncate_str(&loc.value, 30))
                } else {
                    format!("`{}`", loc.value)
                };

                let marker = if i == 0 { "→" } else { " " };
                let effective_marker = if i == 0 { " ✓" } else { "" };

                hover.push_str(&format!(
                    "{} **{}** in `{}`: {}{}\n\n",
                    marker,
                    loc.source.display(),
                    loc.file_name,
                    value_preview,
                    effective_marker
                ));
            }
        }

        hover
    }
}

// ============================================================================
// Completion Context
// ============================================================================

/// Where we are in the document structure
#[derive(Debug)]
enum DocumentContext {
    AfterRequestLine,  // After GET/POST/etc, before HTTP response
    AfterResponseLine, // After HTTP 200, before sections or new entry
    InSection(String), // Inside a section like [Asserts]
    BetweenEntries,    // Between complete request/response blocks
}

#[derive(Debug)]
enum CompletionContext {
    LineStart,                // Start of line, between entries - show methods, snippets
    MethodUrl,                // After HTTP method - show URLs, endpoints, url-like variables
    Section,                  // After [ - show section names
    HttpVersion,              // Typing HTTP - show versions
    HttpStatus,               // After HTTP version - show status codes
    AfterRequest,             // Empty line after request - show headers, request sections
    AfterResponse,            // Empty line after HTTP response - show response sections
    InAsserts,                // Inside [Asserts] - show queries, predicates, filters
    InCaptures,               // Inside [Captures] - show queries, filters
    InOptions,                // Inside [Options] - show options
    InHeaders,                // In request headers area - show common headers
    InQueryParams,            // Inside [Query] - show variables
    InFormParams,             // Inside [Form] - show variables
    InMultipart,              // Inside [Multipart] - show file syntax
    InBasicAuth,              // Inside [BasicAuth] - show username/password
    InCookies,                // Inside [Cookies] - show cookie syntax
    ContentTypeValue,         // After Content-Type: or Accept: - show MIME types
    AcceptEncodingValue,      // After Accept-Encoding: - show encodings
    CacheControlValue,        // After Cache-Control: - show cache directives
    AuthorizationValue,       // After Authorization: - show auth schemes
    ConnectionValue,          // After Connection: - show connection options
    AcceptLanguageValue,      // After Accept-Language: - show language codes
    ContentDispositionValue,  // After Content-Disposition: - show disposition types
    CookieAttribute,          // After cookie "name"[ - show attributes
    CertificateAttribute,     // After certificate - show attributes
    AfterQuery,               // After a query keyword - show predicates, filters
    VariableAfterSingleBrace, // After { - show variables
    VariableAfterDoubleBrace, // After {{ - show variables
    FileBody,                 // After file, - show file paths
    InlineBytes,              // After base64, or hex, - inline bytes, nothing to complete
    JsonBody,                 // In JSON body - show JSON structure
    JsonBodyStart,            // Just typed `{` - offer full schema snippet
    XmlBody,                  // In XML body - show XML structure
    XmlBodyStart,             // Just typed `<` - offer XML body snippet
    RawStringBody,            // In raw string body (backticks)
    General,                  // General context - show variables
}

// ============================================================================
// Main
// ============================================================================

/// Runs the language server over stdio.
/// The language server's diagnostics for `content`, read as the file `path` in a workspace
/// whose folder is `root` (variables, schemas, hooks and cached results all apply). For
/// tools that check text without an editor, such as `hurl-tools mcp`. Each finding is
/// `{line, column, endLine, endColumn, severity, message, source}`, lines and columns 1-based.
pub async fn diagnose(root: &Path, path: &Path, content: &str) -> Vec<serde_json::Value> {
    use futures::StreamExt;
    let (service, socket) = LspService::new(HurlLanguageServer::new);
    // Nothing reads what the server would send an editor: drain it.
    let drain = tokio::spawn(async move {
        let mut socket = socket;
        while socket.next().await.is_some() {}
    });
    let server = service.inner();
    let Ok(root_uri) = Url::from_directory_path(root) else {
        return Vec::new();
    };
    let Ok(uri) = Url::from_file_path(path) else {
        return Vec::new();
    };
    #[allow(deprecated)]
    let params = InitializeParams {
        root_uri: Some(root_uri.clone()),
        workspace_folders: Some(vec![WorkspaceFolder {
            uri: root_uri,
            name: "project".into(),
        }]),
        ..Default::default()
    };
    let _ = server.initialize(params).await;
    let found = server.get_diagnostics(&uri, content).await;
    drop(service);
    drain.abort();
    found
        .into_iter()
        .map(|d| {
            let severity = match d.severity {
                Some(DiagnosticSeverity::ERROR) => "error",
                Some(DiagnosticSeverity::WARNING) => "warning",
                Some(DiagnosticSeverity::INFORMATION) => "info",
                _ => "hint",
            };
            serde_json::json!({
                "line": d.range.start.line + 1,
                "column": d.range.start.character + 1,
                "endLine": d.range.end.line + 1,
                "endColumn": d.range.end.character + 1,
                "severity": severity,
                "message": d.message,
                "source": d.source,
            })
        })
        .collect()
}

/// Ends the process when the client sends `exit`. tower-lsp stops answering then, but
/// keeps reading standard input until it closes, and editors that keep it open (Neovim's
/// `:lsp restart`, `vim.lsp.stop_client`) saw a server that never went away. Exits 0 after
/// `shutdown`, 1 without it, as the protocol says.
struct ExitOnExit<S> {
    inner: S,
    shut_down: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl<S> tower::Service<tower_lsp::jsonrpc::Request> for ExitOnExit<S>
where
    S: tower::Service<tower_lsp::jsonrpc::Request>,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = S::Future;

    fn poll_ready(
        &mut self,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::result::Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, req: tower_lsp::jsonrpc::Request) -> Self::Future {
        use std::sync::atomic::Ordering;
        match req.method() {
            "shutdown" => self.shut_down.store(true, Ordering::SeqCst),
            "exit" => {
                let code = if self.shut_down.load(Ordering::SeqCst) {
                    0
                } else {
                    1
                };
                log("hurl-lsp exiting (exit notification)");
                // A moment for any response still being written.
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    std::process::exit(code);
                });
            }
            _ => {}
        }
        self.inner.call(req)
    }
}

#[tokio::main]
pub async fn main() {
    // Set up panic hook to log panics
    std::panic::set_hook(Box::new(|panic_info| {
        // stderr shows in the editor's language server output; the log may be off.
        let msg = format!("PANIC: {}", panic_info);
        eprintln!("hurl-lsp: {msg}");
        tracing::error!(target: "hurl_lsp", "{msg}");
    }));

    log("hurl-lsp starting");

    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();

    let (service, socket) = LspService::build(HurlLanguageServer::new)
        .custom_method("hurl/requestSchema", HurlLanguageServer::request_schema)
        .custom_method("hurl/activeProfile", HurlLanguageServer::active_profile)
        .custom_method("hurl/variables", HurlLanguageServer::variables_request)
        .finish();
    let service = ExitOnExit {
        inner: service,
        shut_down: Default::default(),
    };
    Server::new(stdin, stdout, socket).serve(service).await;

    log("hurl-lsp exiting");
}

#[cfg(test)]
mod tests {
    //! Regression test suite. Do not modify existing tests — only add new ones for new features.

    use super::*;
    use serde_json::json;
    use std::path::PathBuf;

    #[test]
    fn selected_profile_wins_and_other_profiles_never_do() {
        let loc = |source: VariableSource, value: &str, level: usize| VariableLocation {
            uri: Url::parse("file:///p/.hurl/settings.json").unwrap(),
            line: 0,
            column: 0,
            value: value.to_string(),
            source,
            file_name: String::new(),
            level,
        };
        // No profile selected: .env wins over every profile, as in a run.
        let mut info = VariableInfo::new();
        info.add_source(loc(
            VariableSource::HurlConfigProfile("dev".into()),
            "dev",
            1,
        ));
        info.add_source(loc(VariableSource::EnvFile, "env", 1));
        info.add_source(loc(VariableSource::System, "sys", 0));
        assert_eq!(info.effective().unwrap().value, "env");
        // The selected profile wins over settings and nearer levels, not over captures.
        info.add_source(loc(VariableSource::HurlConfig, "inline", 2));
        info.add_source(loc(
            VariableSource::SelectedProfile("staging".into()),
            "stg",
            1,
        ));
        assert_eq!(info.effective().unwrap().value, "stg");
        info.add_source(loc(VariableSource::HurlCapture, "cap", 0));
        assert_eq!(info.effective().unwrap().value, "cap");
        // Only an unselected profile sets it: shown, for completion and hover.
        let mut only = VariableInfo::new();
        only.add_source(loc(
            VariableSource::HurlConfigProfile("dev".into()),
            "dev",
            1,
        ));
        assert_eq!(only.effective().unwrap().value, "dev");
    }

    #[test]
    fn variable_files_are_the_ones_that_define_variables() {
        assert!(defines_variables("/p/.hurl/.env"));
        assert!(defines_variables("/p/.hurl/.env.local"));
        assert!(defines_variables("/p/.hurl/settings.json"));
        assert!(defines_variables("/p/api/users.hurl"));
        assert!(!defines_variables("/p/package.json"));
        assert!(!defines_variables("/p/settings.json"));
        assert!(!defines_variables("/p/.hurl/schemas/users.schema.json"));
    }

    #[test]
    fn dotenv_lines_read_like_runs_and_never_panic() {
        assert_eq!(dotenv_pair("host=http://x"), Some(("host", "http://x")));
        assert_eq!(dotenv_pair("export token = abc "), Some(("token", "abc")));
        assert_eq!(dotenv_pair("q=\"a b\""), Some(("q", "a b")));
        assert_eq!(dotenv_pair("q='a b'"), Some(("q", "a b")));
        assert_eq!(dotenv_pair("eq=a=b"), Some(("eq", "a=b")));
        // Half-typed values: a lone quote is kept, not sliced (this used to panic).
        assert_eq!(dotenv_pair("lone=\""), Some(("lone", "\"")));
        assert_eq!(dotenv_pair("lone='"), Some(("lone", "'")));
        assert_eq!(dotenv_pair("empty=\"\""), Some(("empty", "")));
        assert_eq!(dotenv_pair("# c=1"), None);
        assert_eq!(dotenv_pair("=x"), None);
        assert_eq!(dotenv_pair("no equals"), None);
    }

    fn make_schema(json: serde_json::Value) -> LoadedSchema {
        let validator = jsonschema::validator_for(&json).unwrap();
        LoadedSchema {
            validator,
            schema_json: json,
            path: PathBuf::from("test.schema.json"),
        }
    }

    // ========================================================================
    // JSONPath completion from the response cache
    // ========================================================================

    #[test]
    fn jsonpath_prefix_detects_open_paths() {
        assert_eq!(jsonpath_prefix("jsonpath \"$.data."), Some("$.data."));
        assert_eq!(jsonpath_prefix("user: jsonpath \"$.us"), Some("$.us"));
        assert_eq!(jsonpath_prefix("jsonpath \"$.a\" == 1"), None);
        assert_eq!(jsonpath_prefix("header \"x\""), None);
    }

    #[test]
    fn parses_typed_paths() {
        assert_eq!(parse_typed_jsonpath("$."), Some((vec![], String::new())));
        assert_eq!(
            parse_typed_jsonpath("$.data.users[0].na"),
            Some((
                vec![
                    PathStep::Key("data".into()),
                    PathStep::Key("users".into()),
                    PathStep::Index(0)
                ],
                "na".into()
            ))
        );
        assert_eq!(
            parse_typed_jsonpath("$['a b'][*]."),
            Some((
                vec![PathStep::Key("a b".into()), PathStep::Wildcard],
                String::new()
            ))
        );
        assert_eq!(parse_typed_jsonpath("$..x"), None);
    }

    #[test]
    fn completes_keys_under_the_path() {
        let body = json!({"data": {"users": [{"id": 1, "full name": "Ada"}]}});
        let labels = |t: &str| {
            jsonpath_completions(&body, t)
                .into_iter()
                .map(|i| i.label)
                .collect::<Vec<_>>()
        };
        assert_eq!(labels("$."), vec!["data"]);
        assert_eq!(labels("$.data.users"), vec!["users"]);
        assert_eq!(
            labels("$.data.users."),
            Vec::<String>::new()
                .into_iter()
                .chain(["[0]".to_string(), "[*]".to_string()])
                .collect::<Vec<_>>()
        );
        let items = jsonpath_completions(&body, "$.data.users[0].");
        let full = items.iter().find(|i| i.label == "full name").unwrap();
        assert_eq!(full.insert_text.as_deref(), Some("['full name']"));
    }

    #[test]
    fn reads_mirrored_cache_with_responses() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join("api")).unwrap();
        std::fs::create_dir_all(root.join(".hurl/cache/api")).unwrap();
        let src = "GET http://x/users\nHTTP 200\n[Asserts]\njsonpath \"$.\n";
        std::fs::write(root.join("api/u.hurl"), src).unwrap();
        let cache = json!({"version": 2, "file": "api/u.hurl", "timestamp": "t", "success": true, "time_ms": 1,
            "entries": [{"index": 1, "line": 1, "end_line": 0, "request": "GET http://x/users", "success": true,
                "status": 200, "time_ms": 1, "asserts": [], "captures": [],
                "response": {"headers": [], "body": {"total": 3}}}]});
        std::fs::write(root.join(".hurl/cache/api/u.hurl.json"), cache.to_string()).unwrap();
        let uri = Url::from_file_path(root.join("api/u.hurl")).unwrap();
        let (service, _) = LspService::new(HurlLanguageServer::new);
        std::fs::create_dir_all(root.join(".hurl")).unwrap();
        let items = service
            .inner()
            .cached_jsonpath_completions(&uri, src, Position::new(3, 11))
            .unwrap();
        assert_eq!(items[0].label, "total");
    }

    /// Saves and edits of many files at once (an API sync applying its changes) must not
    /// hang the server: run it over an in-memory pipe, as VS Code drives it.
    #[test]
    fn saving_while_other_documents_change_does_not_hang() {
        // A deadlocked runtime never fires its own timeouts: watch it from another thread.
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            tokio::runtime::Builder::new_multi_thread()
                .worker_threads(2)
                .enable_all()
                .build()
                .unwrap()
                .block_on(saves_and_edits_over_a_pipe());
            let _ = done_tx.send(());
        });
        done_rx
            .recv_timeout(std::time::Duration::from_secs(60))
            .expect("the server hung on many saves and edits at once");
    }

    async fn saves_and_edits_over_a_pipe() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join(".hurl")).unwrap();
        let (client_end, server_end) = tokio::io::duplex(1 << 20);
        let (server_read, server_write) = tokio::io::split(server_end);
        let (mut client_read, mut client_write) = tokio::io::split(client_end);
        let (service, socket) = LspService::new(HurlLanguageServer::new);
        tokio::spawn(Server::new(server_read, server_write, socket).serve(service));

        // Read everything the server sends; answer its requests; note answer ids.
        let (answered_tx, mut answered_rx) = tokio::sync::mpsc::unbounded_channel::<i64>();
        let (reply_tx, mut reply_rx) = tokio::sync::mpsc::unbounded_channel::<serde_json::Value>();
        tokio::spawn(async move {
            let mut buf = Vec::new();
            let mut chunk = [0u8; 8192];
            loop {
                let n = match client_read.read(&mut chunk).await {
                    Ok(0) | Err(_) => return,
                    Ok(n) => n,
                };
                buf.extend_from_slice(&chunk[..n]);
                while let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                    let head = String::from_utf8_lossy(&buf[..end]).to_string();
                    let len: usize = head
                        .lines()
                        .find_map(|l| l.strip_prefix("Content-Length: "))
                        .and_then(|v| v.trim().parse().ok())
                        .unwrap_or(0);
                    if buf.len() < end + 4 + len {
                        break;
                    }
                    let msg: serde_json::Value =
                        serde_json::from_slice(&buf[end + 4..end + 4 + len]).unwrap();
                    buf.drain(..end + 4 + len);
                    match (msg.get("id").and_then(|v| v.as_i64()), msg.get("method")) {
                        (Some(id), Some(_)) => {
                            let _ =
                                reply_tx.send(json!({"jsonrpc": "2.0", "id": id, "result": null}));
                        }
                        (Some(id), None) => {
                            let _ = answered_tx.send(id);
                        }
                        _ => {}
                    }
                }
            }
        });
        let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel::<serde_json::Value>();
        tokio::spawn(async move {
            loop {
                let msg = tokio::select! {
                    Some(m) = out_rx.recv() => m,
                    Some(m) = reply_rx.recv() => m,
                    else => return,
                };
                let body = msg.to_string();
                let frame = format!("Content-Length: {}\r\n\r\n{body}", body.len());
                if client_write.write_all(frame.as_bytes()).await.is_err() {
                    return;
                }
            }
        });
        let root = Url::from_directory_path(tmp.path()).unwrap();
        let send = |m: serde_json::Value| out_tx.send(m).unwrap();
        send(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
            "params": {"rootUri": root, "capabilities": {}, "workspaceFolders": [{"uri": root, "name": "t"}]}}));
        send(json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}));
        let uris: Vec<Url> = (0..60)
            .map(|i| Url::from_file_path(tmp.path().join(format!("gen{i}.hurl"))).unwrap())
            .collect();
        for u in &uris {
            send(json!({"jsonrpc": "2.0", "method": "textDocument/didOpen",
                "params": {"textDocument": {"uri": u, "languageId": "hurl", "version": 1, "text": ""}}}));
        }
        for u in &uris {
            send(json!({"jsonrpc": "2.0", "method": "textDocument/didChange",
                "params": {"textDocument": {"uri": u, "version": 2}, "contentChanges": [{"text": "GET {{host}}/x/{{id}}\nHTTP 200\n"}]}}));
            send(
                json!({"jsonrpc": "2.0", "method": "textDocument/didSave", "params": {"textDocument": {"uri": u}}}),
            );
        }
        send(
            json!({"jsonrpc": "2.0", "id": 99, "method": "textDocument/documentSymbol",
            "params": {"textDocument": {"uri": uris[0]}}}),
        );
        let answered = tokio::time::timeout(std::time::Duration::from_secs(20), async {
            while let Some(id) = answered_rx.recv().await {
                if id == 99 {
                    return true;
                }
            }
            false
        })
        .await;
        assert_eq!(
            answered,
            Ok(true),
            "the server still answers after many saves and edits"
        );
    }

    #[test]
    fn json_body_snippet_swallows_the_auto_closed_brace() {
        let p = Position {
            line: 3,
            character: 1,
        };
        assert_eq!(json_body_start_end("{}", p).character, 2);
        assert_eq!(json_body_start_end("{ } ", p).character, 4);
        assert_eq!(json_body_start_end("{", p).character, 1);
        assert_eq!(json_body_start_end("{\"a\": 1}", p).character, 1);
    }

    #[test]
    fn accepting_replaces_what_was_typed_and_the_auto_closed_bracket() {
        let apply = |line: &str, col: u32, item: CompletionItem| {
            let mut items = vec![item];
            fix_typed_prefixes(line, Position::new(0, col), &mut items);
            let units: Vec<u16> = line.encode_utf16().collect();
            match &items[0].text_edit {
                Some(CompletionTextEdit::Edit(e)) => format!(
                    "{}{}{}",
                    String::from_utf16_lossy(&units[..e.range.start.character as usize]),
                    e.new_text,
                    String::from_utf16_lossy(&units[e.range.end.character as usize..])
                ),
                _ => "word".into(),
            }
        };
        let plain = |label: &str, insert: Option<&str>| CompletionItem {
            label: label.into(),
            insert_text: insert.map(Into::into),
            ..Default::default()
        };
        let edit = |from: u32, to: u32, text: &str| CompletionItem {
            label: text.into(),
            text_edit: Some(CompletionTextEdit::Edit(TextEdit {
                range: Range::new(Position::new(0, from), Position::new(0, to)),
                new_text: text.into(),
            })),
            ..Default::default()
        };
        let header = || plain("Content-Type", Some("Content-Type: "));
        assert_eq!(apply("Content-Ty", 10, header()), "Content-Type: ");
        assert_eq!(apply("content-ty", 10, header()), "Content-Type: ");
        // A plain word, or a fuzzy one, is left to the editor.
        assert_eq!(apply("Cont", 4, header()), "word");
        assert_eq!(apply("cnt", 3, header()), "word");
        assert_eq!(
            apply(
                "Content-Type: application/js",
                28,
                plain("application/json", None)
            ),
            "Content-Type: application/json"
        );
        assert_eq!(apply("[]", 1, edit(0, 1, "[Asserts]")), "[Asserts]");
        assert_eq!(apply("[As]", 3, edit(2, 3, "[Asserts]")), "[Asserts]");
        assert_eq!(apply("[As", 3, edit(2, 3, "[Asserts]")), "[Asserts]");
        assert_eq!(
            apply("  \"na", 5, edit(5, 5, "\"name\": \"${1:Rex}\"")),
            "  \"name\": \"${1:Rex}\""
        );
        assert_eq!(
            apply("  \"na\"", 5, edit(5, 6, "\"name\": \"$1\"")),
            "  \"name\": \"$1\""
        );
        // A JSONPath key inside a quoted query keeps the quotes around it.
        assert_eq!(apply("jsonpath \"$.na\"", 14, plain("name", None)), "word");
    }

    #[test]
    fn every_snippet_expands_to_valid_hurl() {
        /// Expands a snippet body with each placeholder's default text.
        fn expand(s: &str) -> String {
            fn go(c: &[char], i: &mut usize, out: &mut String, stop: Option<char>) {
                while *i < c.len() {
                    let ch = c[*i];
                    if Some(ch) == stop {
                        *i += 1;
                        return;
                    }
                    if ch == '\\' && matches!(c.get(*i + 1), Some('$' | '}' | '\\')) {
                        out.push(c[*i + 1]);
                        *i += 2;
                    } else if ch == '$' && c.get(*i + 1) == Some(&'{') {
                        *i += 2;
                        while *i < c.len() && c[*i].is_ascii_digit() {
                            *i += 1;
                        }
                        match c.get(*i) {
                            Some(':') => {
                                *i += 1;
                                go(c, i, out, Some('}'));
                            }
                            Some('|') => {
                                *i += 1;
                                let mut first = String::new();
                                while c[*i] != ',' && c[*i] != '|' {
                                    first.push(c[*i]);
                                    *i += 1;
                                }
                                out.push_str(&first);
                                while c[*i] != '}' {
                                    *i += 1;
                                }
                                *i += 1;
                            }
                            _ => *i += 1,
                        }
                    } else if ch == '$' && c.get(*i + 1).is_some_and(|d| d.is_ascii_digit()) {
                        *i += 1;
                        while *i < c.len() && c[*i].is_ascii_digit() {
                            *i += 1;
                        }
                    } else {
                        out.push(ch);
                        *i += 1;
                    }
                }
            }
            let c: Vec<char> = s.chars().collect();
            let mut out = String::new();
            go(&c, &mut 0, &mut out, None);
            out
        }
        let parses = |text: &str| {
            let text = if text.ends_with('\n') {
                text.to_string()
            } else {
                format!("{text}\n")
            };
            [
                text.clone(),
                format!("GET http://x\n{text}"),
                format!("GET http://x\nHTTP 200\n{text}"),
                format!("GET http://x\n{text}HTTP 200\n"),
                format!("POST http://x\n[Multipart]\n{text}"),
            ]
            .iter()
            .any(|t| parser::parse_hurl_file(t).is_ok())
        };
        let mut bodies: Vec<(String, String)> = SNIPPETS
            .iter()
            .map(|(name, _, body, _)| (format!("lsp {name}"), body.to_string()))
            .collect();
        let vscode: serde_json::Value =
            serde_json::from_str(include_str!("../../editors/vscode/snippets/hurl.json")).unwrap();
        for (name, def) in vscode.as_object().unwrap() {
            let body = match &def["body"] {
                serde_json::Value::Array(lines) => lines
                    .iter()
                    .map(|l| l.as_str().unwrap())
                    .collect::<Vec<_>>()
                    .join("\n"),
                serde_json::Value::String(line) => line.clone(),
                _ => continue,
            };
            bodies.push((format!("vscode {name}"), body));
        }
        let broken: Vec<String> = bodies
            .iter()
            .filter(|(_, body)| !parses(&expand(body)))
            .map(|(name, body)| format!("{name}:\n{}", expand(body)))
            .collect();
        assert!(
            broken.is_empty(),
            "snippets that don't parse:\n{}",
            broken.join("\n---\n")
        );
        assert!(bodies.len() >= 80, "found {} snippets", bodies.len());
    }

    #[test]
    fn body_files_list_real_files_nearest_first() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("fixtures/img")).unwrap();
        std::fs::create_dir_all(root.join(".hurl")).unwrap();
        std::fs::create_dir_all(root.join("node_modules/x")).unwrap();
        for f in [
            "photo.png",
            "a.hurl",
            "fixtures/doc.pdf",
            "fixtures/img/cat.jpg",
            ".hurl/.env",
            "node_modules/x/y.json",
        ] {
            std::fs::write(root.join(f), "x").unwrap();
        }
        assert_eq!(
            body_file_candidates(root),
            vec!["photo.png", "fixtures/doc.pdf", "fixtures/img/cat.jpg"]
        );
    }

    #[test]
    fn schema_skeleton_follows_refs_all_of_and_arrays() {
        let schema = serde_json::json!({
            "allOf": [{ "$ref": "#/$defs/Base" }, { "properties": { "tags": { "type": "array", "items": { "type": "string" } } } }],
            "$defs": { "Base": { "type": "object", "properties": { "id": { "type": "integer" }, "owner": { "oneOf": [{ "type": "object", "properties": { "name": { "type": "string" } } }] } } } }
        });
        let v = schema_skeleton(&schema, &schema, 0);
        assert_eq!(
            v,
            serde_json::json!({ "id": 0, "owner": { "name": "" }, "tags": [""] })
        );
        let items = jsonpath_completions(&v, "$.owner.");
        assert_eq!(
            items.iter().map(|i| i.label.as_str()).collect::<Vec<_>>(),
            vec!["name"]
        );
    }

    #[test]
    fn accepting_a_variable_writes_one_pair_of_braces() {
        let apply = |line: &str, col: u32| {
            let mut items = vec![CompletionItem {
                label: "{{host}}".into(),
                kind: Some(CompletionItemKind::VARIABLE),
                ..Default::default()
            }];
            fix_variable_edits(line, Position::new(0, col), &mut items);
            let Some(CompletionTextEdit::Edit(e)) = &items[0].text_edit else {
                panic!("no edit")
            };
            let units: Vec<u16> = line.encode_utf16().collect();
            let (s, en) = (
                e.range.start.character as usize,
                e.range.end.character as usize,
            );
            format!(
                "{}{}{}",
                String::from_utf16_lossy(&units[..s]),
                e.new_text,
                String::from_utf16_lossy(&units[en..])
            )
        };
        assert_eq!(apply("POST {{", 7), "POST {{host}}");
        assert_eq!(apply("POST {{}}", 7), "POST {{host}}");
        assert_eq!(apply("POST {{ho", 9), "POST {{host}}");
        assert_eq!(apply("POST {{ho}}/x", 9), "POST {{host}}/x");
        assert_eq!(apply("POST {{ho", 8), "POST {{host}}o");
        assert_eq!(
            apply("Authorization: Bearer ho", 24),
            "Authorization: Bearer {{host}}"
        );
        assert_eq!(apply("GET {{a}}/{{", 12), "GET {{a}}/{{host}}");
        assert_eq!(apply("é {{", 4), "é {{host}}");
        // Picking another variable inside an existing one replaces it whole.
        assert_eq!(apply("GET {{user}}/anything", 10), "GET {{host}}/anything");
        assert_eq!(apply("GET {{user}}/anything", 6), "GET {{host}}/anything");
        assert_eq!(apply("GET {{user}}/anything", 8), "GET {{host}}/anything");
    }

    #[test]
    fn a_blank_line_under_asserts_completes_queries() {
        for (src, line) in [
            ("GET http://a\nHTTP 200\n[Asserts]\n", 3),
            ("GET http://a\nHTTP 200\n[Asserts]\n\n", 3),
            ("GET http://a\nHTTP 200\n[Asserts]\nstatus == 200\n", 4),
        ] {
            assert!(
                matches!(
                    get_completion_context(src, Position::new(line, 0)),
                    CompletionContext::InAsserts
                ),
                "{src:?} line {line}"
            );
        }
        assert!(matches!(
            get_completion_context("GET http://a\nHTTP 200\n[Captures]\n", Position::new(3, 0)),
            CompletionContext::InCaptures
        ));
    }

    #[test]
    fn document_symbol_selection_is_inside_its_range() {
        for src in [
            "GET http://a\n",
            "GET http://a",
            "GET http://a/very/long/url/that/is/longer/than/the/next/line\nHTTP 200\n\nPOST http://b\n",
            "# c\nGET http://a\n\n\n",
            "GET http://a\nHTTP 200\n[Asserts]\njsonpath \"$.GETTER\" exists\nPUT http://b\n{\n}\n",
        ] {
            let syms = document_symbols(src);
            assert!(!syms.is_empty(), "{src:?}");
            for s in &syms {
                let (r, sel) = (s.range, s.selection_range);
                assert!(sel.start >= r.start && sel.end <= r.end, "{src:?}: {sel:?} not in {r:?}");
            }
        }
        assert_eq!(
            document_symbols(
                "GET http://a\nHTTP 200\n[Asserts]\njsonpath \"$.GETTER\" exists\nPUT http://b\n"
            )
            .len(),
            2
        );
    }

    #[tokio::test]
    async fn projects_inherit_variables_from_the_workspace_levels_above() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join(".hurl")).unwrap();
        std::fs::write(root.join(".hurl/.env"), "token=ws\nhost=ws\n").unwrap();
        std::fs::write(
            root.join(".hurl/settings.json"),
            r#"{"variables": {"inline": {"region": "eu"}}}"#,
        )
        .unwrap();
        std::fs::create_dir_all(root.join("pets/.hurl")).unwrap();
        std::fs::write(root.join("pets/.hurl/.env"), "host=pets\n").unwrap();
        std::fs::create_dir_all(root.join("alone/.hurl")).unwrap();
        std::fs::write(
            root.join("alone/.hurl/settings.json"),
            r#"{"inherit": false}"#,
        )
        .unwrap();
        let (service, _) = LspService::new(HurlLanguageServer::new);
        let server = service.inner();
        let undefined = |diags: Vec<Diagnostic>| -> Vec<String> {
            diags
                .into_iter()
                .filter(|d| d.message.contains("not defined"))
                .map(|d| d.message)
                .collect()
        };
        let src = "GET {{host}}/x?r={{region}}\nAuthorization: {{token}}\n";
        let pets = Url::from_file_path(root.join("pets/a.hurl")).unwrap();
        assert!(undefined(server.get_diagnostics(&pets, src).await).is_empty());
        let vars = server.load_all_variables(&root.join("pets"));
        assert!(vars.contains_key("TOKEN") || vars.contains_key("token"));
        assert_eq!(
            vars["host"].effective().map(|l| l.value.as_str()),
            Some("pets"),
            "the nearest level's value wins, as in the runner"
        );
        let alone = Url::from_file_path(root.join("alone/a.hurl")).unwrap();
        assert_eq!(
            undefined(server.get_diagnostics(&alone, src).await).len(),
            3
        );
    }

    #[tokio::test]
    async fn the_nearest_level_wins_over_settings_above_and_inactive_env_files_rank_last() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join(".hurl")).unwrap();
        std::fs::write(
            root.join(".hurl/settings.json"),
            r#"{"variables": {"inline": {"user": "thomas", "region": "eu"}}}"#,
        )
        .unwrap();
        std::fs::create_dir_all(root.join("orders/.hurl/scripts")).unwrap();
        std::fs::write(
            root.join("orders/.hurl/.env"),
            "user=thomas o'neil
",
        )
        .unwrap();
        std::fs::write(
            root.join("orders/.hurl/.env.zz-staging"),
            "user=staging
",
        )
        .unwrap();
        let (service, _) = LspService::new(HurlLanguageServer::new);
        let server = service.inner();
        let vars = server.load_all_variables(&root.join("orders"));
        let user = vars["user"].effective().unwrap();
        assert_eq!(user.value, "thomas o'neil", "as in the runner");
        assert_eq!(user.file_name, "orders/.hurl/.env", "hovers name the level");
        assert_eq!(vars["region"].effective().unwrap().value, "eu");
        assert_eq!(
            vars["user"].all_sources().last().unwrap().value,
            "staging",
            "an env file HURL_ENV does not name ranks last"
        );
        // So an inline query parameter with the nearest value gets the encoding warning.
        let uri = Url::from_file_path(root.join("orders/a.hurl")).unwrap();
        let diags = server
            .get_diagnostics(&uri, "GET http://localhost:8080/x?who={{user}}\nHTTP 200\n")
            .await;
        assert!(
            diags.iter().any(|d| d.message.contains("can't carry")),
            "{diags:?}"
        );
        assert!(
            !diags
                .iter()
                .any(|d| d.message.contains("space after the colon")),
            "a request line is not a header: {diags:?}"
        );
    }

    /// A name without a value is one problem, however often it is used. Outside a project it
    /// is only a note: the value may come from the command line.
    #[tokio::test]
    async fn an_undefined_variable_is_reported_once() {
        let src = "GET {{host}}/a\nHTTP 200\n\nGET {{host}}/b?q={{key}}\nHTTP 200\n";
        for (project, severity) in [
            (true, DiagnosticSeverity::WARNING),
            (false, DiagnosticSeverity::INFORMATION),
        ] {
            let tmp = tempfile::tempdir().unwrap();
            if project {
                std::fs::create_dir_all(tmp.path().join(".hurl")).unwrap();
            }
            let uri = Url::from_file_path(tmp.path().join("a.hurl")).unwrap();
            let (service, _) = LspService::new(HurlLanguageServer::new);
            let diags = service.inner().get_diagnostics(&uri, src).await;
            let undefined: Vec<_> = diags
                .iter()
                .filter(|d| d.message.contains("is used but not defined"))
                .map(|d| (d.range.start.line, d.severity))
                .collect();
            assert_eq!(undefined, [(0, Some(severity)), (3, Some(severity))]);
        }
    }

    /// A value that another file captures or sets in a script is defined: runs pass it on.
    #[tokio::test]
    async fn values_of_other_files_are_not_undefined() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        fs::create_dir_all(root.join(".hurl/scripts")).unwrap();
        fs::write(
            root.join(".hurl/scripts/keep.js"),
            "vars.set(\"tenant\", 1);\n",
        )
        .unwrap();
        fs::write(
            root.join("login.hurl"),
            "# @after keep.js\nGET http://a\nHTTP 200\n[Captures]\ntoken: jsonpath \"$.t\"\n",
        )
        .unwrap();
        let src = "GET http://a/{{token}}/{{tenant}}/{{nowhere}}\nHTTP 200\n";
        let path = root.join("users.hurl");
        fs::write(&path, src).unwrap();
        let (service, _socket) = LspService::new(HurlLanguageServer::new);
        let uri = Url::from_file_path(&path).unwrap();
        let diags = service.inner().get_diagnostics(&uri, src).await;
        let found: Vec<_> = diags
            .iter()
            .filter(|d| matches!(&d.code, Some(NumberOrString::String(c)) if c == "L004"))
            .map(|d| d.message.lines().next().unwrap())
            .collect();
        assert_eq!(found, ["Variable `nowhere` is used but not defined."]);
    }

    /// Variables as Hurl reads them: `{{ name }}` with spaces, `-` in names, and names that
    /// `[Options] variable:` defines for the next requests.
    #[tokio::test]
    async fn variables_read_like_hurl() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join(".hurl")).unwrap();
        let uri = Url::from_file_path(root.join("a.hurl")).unwrap();
        let (service, _) = LspService::new(HurlLanguageServer::new);
        let server = service.inner();
        let src = "GET http://x/{{ missing-one }}\n[Options]\nvariable: api-key=1\nHTTP 200\n\nGET http://x/{{api-key}}?d={{ newDate }}\nHTTP 200\n[Asserts]\nbytes decode \"utf-8\" == \"x\"\n";
        let diags = server.get_diagnostics(&uri, src).await;
        let undefined: Vec<_> = diags
            .iter()
            .filter(|d| d.message.contains("is used but not defined"))
            .map(|d| d.message.lines().next().unwrap().to_string())
            .collect();
        assert_eq!(
            undefined,
            vec!["Variable `missing-one` is used but not defined.".to_string()],
            "{diags:?}"
        );
        let old = diags
            .iter()
            .find(|d| d.message.contains("older name"))
            .expect("decode flagged");
        assert_eq!(old.tags, Some(vec![DiagnosticTag::DEPRECATED]));
        assert_eq!((old.range.start.line, old.range.start.character), (8, 6));
    }

    #[tokio::test]
    async fn captured_values_are_those_of_the_selected_profile() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path();
        let root = ws.join("api");
        std::fs::create_dir_all(ws.join(".git")).unwrap();
        for (file, text) in [
            (".hurl/.env.cache", "upper=1\n"),
            ("api/.hurl/.env.cache", "token=plain\n"),
            ("api/.hurl/.env.cache.dev", "token=dev\n"),
            ("api/.hurl/.env.cache.x%20y", "token=xy\n"),
        ] {
            let path = ws.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        let (service, _) = LspService::new(HurlLanguageServer::new);
        let server = service.inner();
        let key = root_key(&root);
        for (profile, value) in [
            (None, Some("plain")),
            (Some("dev"), Some("dev")),
            (Some("x y"), Some("xy")),
            (Some("prod"), None),
        ] {
            match profile {
                Some(p) => server.active_profiles.insert(key.clone(), p.to_string()),
                None => server.active_profiles.remove(&key).map(|(_, p)| p),
            };
            let vars = server.load_all_variables(&root);
            let token = vars.get("token");
            assert_eq!(
                token.and_then(|v| v.effective()).map(|l| l.value.as_str()),
                value,
                "{profile:?}"
            );
            assert!(token.is_none_or(|v| v.all_sources().len() == 1));
            assert!(!vars.contains_key("upper"), "runs don't read it");
        }
    }

    #[test]
    fn hooks_come_from_the_workspace_when_the_project_lacks_them() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::create_dir_all(root.join(".hurl/scripts")).unwrap();
        std::fs::write(
            root.join(".hurl/scripts/stamp.js"),
            "export function before() {}\n",
        )
        .unwrap();
        std::fs::create_dir_all(root.join("orders/.hurl/scripts")).unwrap();
        let scripts = root.join("orders/.hurl/scripts");
        assert!(
            script_hooks::diagnostics("# @before stamp.js\nGET http://x\n", &scripts).is_empty()
        );
        assert_eq!(script_hooks::list_scripts(&scripts), vec!["stamp.js"]);
        let missing = script_hooks::diagnostics("# @before nope.js\nGET http://x\n", &scripts);
        assert_eq!(missing.len(), 1);
    }

    #[tokio::test]
    async fn checks_form_fields_json_blocks_and_files_against_the_project() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join(".hurl/schemas/request")).unwrap();
        std::fs::create_dir_all(root.join("api")).unwrap();
        std::fs::write(root.join("api/cat.png"), [0u8, 1]).unwrap();
        std::fs::write(
            root.join(".hurl/schemas/request/upload.schema.json"),
            json!({"x-url": "**/upload", "x-method": "POST", "x-content-type": "multipart/form-data",
                "type": "object", "required": ["title", "photo"],
                "properties": {"title": {"type": "string"}, "tags": {"enum": ["a", "b"]},
                    "photo": {"type": "string", "format": "binary"}}})
            .to_string(),
        )
        .unwrap();
        std::fs::write(
            root.join(".hurl/schemas/request/users.schema.json"),
            json!({"x-url": "**/users", "type": "object", "required": ["name"],
                "properties": {"name": {"type": "string"}}})
            .to_string(),
        )
        .unwrap();
        let src = "POST http://x/upload\n[Multipart]\nphoto: file,cat.png;\n\n\nPOST http://x/users\n```json\n{\"nom\": 1}\n```\n\nPOST http://x/upload\n[Multipart]\ntitle: t\nphoto: file,dog.png;\n";
        let uri = Url::from_file_path(root.join("api/a.hurl")).unwrap();
        let (service, _) = LspService::new(HurlLanguageServer::new);
        let codes: Vec<(u32, String)> = service
            .inner()
            .get_diagnostics(&uri, src)
            .await
            .into_iter()
            .filter_map(|d| match d.code {
                // S001 is also the tab-style hint (source hurl-lsp): keep the schema ones.
                Some(NumberOrString::String(c))
                    if c == "F001"
                        || (c.starts_with('S') && d.source.as_deref() == Some("hurl-schema")) =>
                {
                    Some((d.range.start.line, c))
                }
                _ => None,
            })
            .collect();
        // Missing `title`; the ```json block fails the users schema; dog.png is missing
        // next to the .hurl file (cat.png, beside it, is found).
        assert_eq!(
            codes,
            vec![
                (1, "S004".to_string()),
                (6, "S001".to_string()),
                (13, "F001".to_string())
            ]
        );
        let lines: Vec<&str> = src.lines().collect();
        let mut items =
            service
                .inner()
                .form_field_completions(&uri, &lines, Position::new(3, 0), true);
        // Required fields sort first; `photo` is already written.
        items.sort_by(|a, b| a.sort_text.cmp(&b.sort_text));
        let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
        assert_eq!(labels, vec!["title", "tags"]);
        assert_eq!(items[1].insert_text.as_deref(), Some("tags: ${1|a,b|}"));
    }

    #[tokio::test]
    async fn request_schema_returns_the_form_schema_for_the_request_form() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join(".hurl/schemas/request")).unwrap();
        std::fs::write(
            root.join(".hurl/schemas/request/upload.schema.json"),
            json!({"x-url": "**/upload", "x-method": "POST", "x-content-type": "multipart/form-data",
                "type": "object", "required": ["photo"],
                "properties": {"title": {"type": "string"}, "photo": {"type": "string", "format": "binary"}}})
            .to_string(),
        )
        .unwrap();
        let src = "GET http://x/other\n\nPOST http://x/upload\n[Multipart]\ntitle: t\n";
        let uri = Url::from_file_path(root.join("a.hurl")).unwrap();
        let (service, _) = LspService::new(HurlLanguageServer::new);
        let v = service.inner().request_schema_for(&uri, src, 2);
        assert_eq!(v["multipart"]["name"], "upload");
        assert_eq!(v["multipart"]["required"], json!(["photo"]));
        assert_eq!(v["multipart"]["properties"]["photo"]["format"], "binary");
        assert!(v["form"].is_null());
        assert!(v["query"].is_null());
        assert!(v["json"].is_null(), "the upload schema is multipart only");
        let other = service.inner().request_schema_for(&uri, src, 0);
        assert!(other["multipart"].is_null(), "GET /other matches no schema");
    }

    #[test]
    fn loads_schemas_written_by_sync() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let dir = root.join(".hurl/schemas/generated");
        std::fs::create_dir_all(&dir).unwrap();
        let schema = |method: &str, status: Option<&str>| {
            let mut s = json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "x-url": "**/pets",
                "x-method": method, "x-content-type": "application/json", "type": "object",
                "properties": {"name": {"type": "string"}}, "required": ["name"]});
            if let Some(st) = status {
                s["x-status"] = json!(st);
            }
            s.to_string()
        };
        std::fs::write(
            dir.join("pets.addPet.request.schema.json"),
            schema("POST", None),
        )
        .unwrap();
        std::fs::write(
            dir.join("pets.listPets.200.schema.json"),
            schema("GET", Some("200")),
        )
        .unwrap();
        let (service, _) = LspService::new(HurlLanguageServer::new);
        let server = service.inner();
        let cache = server.load_schemas(root);
        assert_eq!(cache.request_schemas.len(), 1);
        assert_eq!(cache.response_schemas.len(), 1);
        let found = server.find_schema(
            &cache.request_schemas,
            "{{host}}/pets",
            Some("application/json"),
            Some("POST"),
        );
        assert!(
            found.is_some(),
            "the POST body schema matches {{host}}/pets"
        );
        assert!(server
            .find_schema(&cache.request_schemas, "{{host}}/pets", None, Some("GET"))
            .is_none());
    }

    /// A schema written after the first read but before the client watches files sends no
    /// event, so the server reads schemas again once the client has answered.
    #[tokio::test]
    async fn schemas_written_before_the_watcher_starts_are_found() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join(".hurl/schemas/request");
        std::fs::create_dir_all(&dir).unwrap();
        let key = tmp.path().to_string_lossy().to_string();
        let (service, socket) = LspService::new(HurlLanguageServer::new);
        // No client answers here, so registering the watcher fails at once.
        drop(socket);
        let server = service.inner();
        let schemas = |s: &HurlLanguageServer| {
            s.schemas
                .entry(key.clone())
                .or_insert_with(|| s.load_schemas(tmp.path()))
                .request_schemas
                .len()
        };
        assert_eq!(schemas(server), 0);
        std::fs::write(dir.join("pets.schema.json"), r#"{"type": "object"}"#).unwrap();
        assert_eq!(schemas(server), 0, "read once");
        server.initialized(InitializedParams {}).await;
        assert_eq!(schemas(server), 1);
    }

    #[test]
    fn completes_xpath_and_headers_from_a_v3_cache() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        std::fs::create_dir_all(root.join(".hurl/cache")).unwrap();
        let src = "GET http://x/feed\nHTTP 200\n[Asserts]\nxpath \"/rss/channel/\nheader \"Con\nxpath \"//ti\n";
        std::fs::write(root.join("feed.hurl"), src).unwrap();
        let cache = json!({"version": 3, "file": "feed.hurl", "timestamp": "t", "success": true, "time_ms": 1,
            "entries": [{"index": 1, "line": 1, "end_line": 0, "request": "GET http://x/feed", "success": true,
                "status": 200, "time_ms": 1, "asserts": [], "captures": [], "name": "feed",
                "started_at": "2026-12-14T00:00:00Z", "variables": [{"name": "host", "source": ".hurl/.env"}],
                "response": {"headers": [{"name": "Content-Type", "value": "application/rss+xml"}],
                    "body": "<rss><channel><title>T</title><item><title>A</title></item><link/></channel></rss>"}}]});
        std::fs::write(root.join(".hurl/cache/feed.hurl.json"), cache.to_string()).unwrap();
        let uri = Url::from_file_path(root.join("feed.hurl")).unwrap();
        let (service, _) = LspService::new(HurlLanguageServer::new);
        let labels = |line: u32, ch: u32| -> Vec<String> {
            service
                .inner()
                .cached_jsonpath_completions(&uri, src, Position::new(line, ch))
                .unwrap_or_default()
                .into_iter()
                .map(|i| i.label)
                .collect()
        };
        assert_eq!(labels(3, 20), vec!["item", "link", "title"]);
        assert_eq!(labels(4, 11), vec!["Content-Type"]);
        assert_eq!(labels(5, 11), vec!["title"]);
        // An edited request (stale content hash) still completes from its last response.
        let edited =
            "GET http://x/one\nHTTP 200\n\nGET http://x/feed\nHTTP 200\n[Asserts]\nheader \"\"\n";
        std::fs::write(root.join("feed.hurl"), edited).unwrap();
        let stale = json!({"version": 3, "file": "feed.hurl", "timestamp": "t", "success": true, "time_ms": 1,
            "entries": [
                {"index": 1, "line": 1, "end_line": 3, "content_hash": "old", "request": "GET http://x/one", "success": true,
                 "status": 200, "time_ms": 1, "asserts": [], "captures": [], "response": {"headers": [{"name": "X-One", "value": "1"}]}},
                {"index": 2, "line": 3, "end_line": 6, "content_hash": "old", "request": "GET http://x/feed", "success": true,
                 "status": 200, "time_ms": 1, "asserts": [], "captures": [], "response": {"headers": [{"name": "ETag", "value": "w/1"}]}}]});
        std::fs::write(root.join(".hurl/cache/feed.hurl.json"), stale.to_string()).unwrap();
        let items: Vec<String> = service
            .inner()
            .cached_jsonpath_completions(&uri, edited, Position::new(6, 8))
            .unwrap()
            .into_iter()
            .map(|i| i.label)
            .collect();
        assert_eq!(items, vec!["ETag"]);
        // No cached response: nothing rather than keywords.
        std::fs::remove_file(root.join(".hurl/cache/feed.hurl.json")).unwrap();
        assert_eq!(
            service
                .inner()
                .cached_jsonpath_completions(&uri, edited, Position::new(6, 8))
                .map(|v| v.len()),
            Some(0)
        );
    }

    // ========================================================================
    // Project secrets
    // ========================================================================

    #[test]
    fn system_variable_maps_hurl_prefixes() {
        assert_eq!(
            system_variable("HURL_SECRET_token", "s3cret".into()),
            Some(("token".into(), "<secret>".into()))
        );
        assert_eq!(
            system_variable("HURL_VARIABLE_host", "h".into()),
            Some(("host".into(), "h".into()))
        );
        assert_eq!(system_variable("HURL_HOST", "h".into()), None);
        assert_eq!(system_variable("HURL_TOOLS_LOG", "debug".into()), None);
        assert_eq!(system_variable("HURL_VERBOSE", "1".into()), None);
        assert_eq!(system_variable("HURL_SECRET_", "x".into()), None);
        assert_eq!(system_variable("PATH", "x".into()), None);
    }

    #[test]
    fn required_secrets_are_defined_and_masked() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(tmp.path().join(".hurl")).unwrap();
        std::fs::write(
            tmp.path().join(".hurl/settings.json"),
            r#"{ "variables": { "requiredSecrets": ["api_key"] } }"#,
        )
        .unwrap();
        let (service, _) = LspService::new(HurlLanguageServer::new);
        let vars = service.inner().load_all_variables(tmp.path());
        let info = vars.get("api_key").expect("api_key defined");
        assert!(info.sources.iter().all(|l| l.value == "<secret>"));
    }

    // ========================================================================
    // 2A. URL Pattern Matching
    // ========================================================================

    #[test]
    fn url_pattern_exact_path() {
        assert!(url_matches_pattern("https://api.com/users", "**/users"));
    }

    #[test]
    fn url_pattern_wildcard_segment() {
        assert!(url_matches_pattern(
            "https://api.com/users/123",
            "**/users/*"
        ));
    }

    #[test]
    fn url_pattern_double_star_prefix() {
        assert!(url_matches_pattern(
            "https://api.com/api/v1/users",
            "**/users"
        ));
    }

    #[test]
    fn url_pattern_no_match() {
        assert!(!url_matches_pattern("https://api.com/posts", "**/users"));
    }

    #[test]
    fn url_pattern_with_query_string() {
        assert!(url_matches_pattern(
            "https://api.com/users?page=1",
            "**/users"
        ));
    }

    #[test]
    fn url_pattern_nested_wildcards() {
        assert!(url_matches_pattern(
            "https://api.com/api/posts/42/comments",
            "**/posts/*/comments"
        ));
    }

    #[test]
    fn url_pattern_template_variable() {
        assert!(url_matches_pattern("{{host}}/users", "**/users"));
    }

    #[test]
    fn url_pattern_empty() {
        assert!(match_pattern_parts(&[], &[]));
    }

    // ========================================================================
    // 2B. Completion Context
    // ========================================================================

    #[test]
    fn ctx_empty_file() {
        assert!(matches!(
            get_completion_context(
                "",
                Position {
                    line: 0,
                    character: 0
                }
            ),
            CompletionContext::LineStart
        ));
    }

    #[test]
    fn ctx_line_start_between_entries() {
        let content = "GET https://api.com\nHTTP 200\n\n";
        assert!(matches!(
            get_completion_context(
                content,
                Position {
                    line: 2,
                    character: 0
                }
            ),
            CompletionContext::LineStart
        ));
    }

    #[test]
    fn ctx_method_url_get() {
        assert!(matches!(
            get_completion_context(
                "GET ",
                Position {
                    line: 0,
                    character: 4
                }
            ),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn ctx_method_url_post() {
        assert!(matches!(
            get_completion_context(
                "POST ",
                Position {
                    line: 0,
                    character: 5
                }
            ),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn ctx_http_version() {
        assert!(matches!(
            get_completion_context(
                "HTTP",
                Position {
                    line: 0,
                    character: 4
                }
            ),
            CompletionContext::HttpVersion
        ));
    }

    #[test]
    fn ctx_http_status() {
        assert!(matches!(
            get_completion_context(
                "HTTP 2",
                Position {
                    line: 0,
                    character: 6
                }
            ),
            CompletionContext::HttpStatus
        ));
    }

    #[test]
    fn ctx_after_request() {
        let content = "GET {{host}}/api\n";
        assert!(matches!(
            get_completion_context(
                content,
                Position {
                    line: 1,
                    character: 0
                }
            ),
            CompletionContext::AfterRequest
        ));
    }

    #[test]
    fn ctx_section_bracket() {
        let content = "GET url\n[";
        assert!(matches!(
            get_completion_context(
                content,
                Position {
                    line: 1,
                    character: 1
                }
            ),
            CompletionContext::Section
        ));
    }

    #[test]
    fn ctx_in_asserts() {
        let content = "GET url\nHTTP 200\n[Asserts]\n";
        assert!(matches!(
            get_completion_context(
                content,
                Position {
                    line: 3,
                    character: 0
                }
            ),
            CompletionContext::InAsserts
        ));
    }

    #[test]
    fn ctx_in_captures() {
        let content = "GET url\nHTTP 200\n[Captures]\n";
        assert!(matches!(
            get_completion_context(
                content,
                Position {
                    line: 3,
                    character: 0
                }
            ),
            CompletionContext::InCaptures
        ));
    }

    #[test]
    fn ctx_in_options() {
        let content = "GET url\n[Options]\n";
        assert!(matches!(
            get_completion_context(
                content,
                Position {
                    line: 2,
                    character: 0
                }
            ),
            CompletionContext::InOptions
        ));
    }

    #[test]
    fn ctx_after_query() {
        let content = "GET url\nHTTP 200\n[Asserts]\nstatus ==";
        assert!(matches!(
            get_completion_context(
                content,
                Position {
                    line: 3,
                    character: 9
                }
            ),
            CompletionContext::AfterQuery
        ));
    }

    #[test]
    fn ctx_json_body_start() {
        let content = "POST url\n{";
        assert!(matches!(
            get_completion_context(
                content,
                Position {
                    line: 1,
                    character: 1
                }
            ),
            CompletionContext::JsonBodyStart
        ));
    }

    #[test]
    fn ctx_json_body_inside() {
        // Inside an existing JSON body, non-empty line triggers JsonBody
        let content = "POST url\n{\n  \"";
        assert!(matches!(
            get_completion_context(
                content,
                Position {
                    line: 2,
                    character: 3
                }
            ),
            CompletionContext::JsonBody
        ));
    }

    #[test]
    fn ctx_variable_double_brace() {
        // Double brace NOT at line start (after "GET ")
        let content = "GET {{";
        assert!(matches!(
            get_completion_context(
                content,
                Position {
                    line: 0,
                    character: 6
                }
            ),
            CompletionContext::VariableAfterDoubleBrace | CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn ctx_variable_double_brace_in_header() {
        let content = "GET url\nAuthorization: Bearer {{";
        assert!(matches!(
            get_completion_context(
                content,
                Position {
                    line: 1,
                    character: 30
                }
            ),
            CompletionContext::VariableAfterDoubleBrace
        ));
    }

    #[test]
    fn ctx_half_typed_variable() {
        for line in [
            "Authorization: Bearer {{to",
            "Accept: {{to",
            "GET {{ho",
            "GET {{host}}/x/{{i",
            "X-Id: {{ na",
        ] {
            let content = format!("GET url\n{line}}}}}");
            let at = Position::new(1, line.len() as u32);
            assert!(
                matches!(
                    get_completion_context(&content, at),
                    CompletionContext::VariableAfterDoubleBrace
                ),
                "{line}"
            );
        }
        assert_eq!(open_variable("GET {{host}}/x"), None);
        assert_eq!(open_variable("X: {{getEnv \"A"), None);
    }

    #[test]
    fn ctx_content_type_value() {
        let content = "GET url\nContent-Type: ";
        assert!(matches!(
            get_completion_context(
                content,
                Position {
                    line: 1,
                    character: 14
                }
            ),
            CompletionContext::ContentTypeValue
        ));
    }

    #[test]
    fn ctx_authorization_value() {
        let content = "GET url\nAuthorization: ";
        assert!(matches!(
            get_completion_context(
                content,
                Position {
                    line: 1,
                    character: 15
                }
            ),
            CompletionContext::AuthorizationValue
        ));
    }

    #[test]
    fn ctx_cache_control_value() {
        let content = "GET url\nCache-Control: ";
        assert!(matches!(
            get_completion_context(
                content,
                Position {
                    line: 1,
                    character: 15
                }
            ),
            CompletionContext::CacheControlValue
        ));
    }

    #[test]
    fn ctx_file_body() {
        let content = "POST url\nfile,";
        assert!(matches!(
            get_completion_context(
                content,
                Position {
                    line: 1,
                    character: 5
                }
            ),
            CompletionContext::FileBody
        ));
    }

    #[test]
    fn ctx_xml_body_start() {
        let content = "POST url\n<";
        assert!(matches!(
            get_completion_context(
                content,
                Position {
                    line: 1,
                    character: 1
                }
            ),
            CompletionContext::XmlBodyStart
        ));
    }

    #[test]
    fn ctx_in_query_params() {
        let content = "GET url\n[Query]\n";
        assert!(matches!(
            get_completion_context(
                content,
                Position {
                    line: 2,
                    character: 0
                }
            ),
            CompletionContext::InQueryParams
        ));
    }

    #[test]
    fn ctx_in_form_params() {
        let content = "GET url\n[Form]\n";
        assert!(matches!(
            get_completion_context(
                content,
                Position {
                    line: 2,
                    character: 0
                }
            ),
            CompletionContext::InFormParams
        ));
    }

    #[test]
    fn ctx_in_basic_auth() {
        let content = "GET url\n[BasicAuth]\n";
        assert!(matches!(
            get_completion_context(
                content,
                Position {
                    line: 2,
                    character: 0
                }
            ),
            CompletionContext::InBasicAuth
        ));
    }

    #[test]
    fn ctx_in_headers() {
        let content = "GET url\nX-Custom";
        assert!(matches!(
            get_completion_context(
                content,
                Position {
                    line: 1,
                    character: 8
                }
            ),
            CompletionContext::InHeaders
        ));
    }

    // ========================================================================
    // 2C. Document Context
    // ========================================================================

    #[test]
    fn doc_ctx_empty() {
        assert!(matches!(
            get_document_context(&[], 0),
            DocumentContext::BetweenEntries
        ));
    }

    #[test]
    fn doc_ctx_after_request() {
        let lines = vec!["GET url", ""];
        assert!(matches!(
            get_document_context(&lines, 1),
            DocumentContext::AfterRequestLine
        ));
    }

    #[test]
    fn doc_ctx_after_response() {
        // Empty line after HTTP response with no section -> BetweenEntries
        // (empty line causes crossed_empty_line=true, triggering new block)
        let lines = vec!["GET url", "HTTP 200", ""];
        assert!(matches!(
            get_document_context(&lines, 2),
            DocumentContext::BetweenEntries
        ));
    }

    #[test]
    fn doc_ctx_after_response_no_blank() {
        // Non-empty line immediately after HTTP response -> AfterResponseLine
        let lines = vec!["GET url", "HTTP 200", "[Asserts]"];
        assert!(matches!(
            get_document_context(&lines, 1),
            DocumentContext::AfterResponseLine
        ));
    }

    #[test]
    fn doc_ctx_in_asserts() {
        // Non-empty line inside [Asserts] section (no blank line crossing)
        let lines = vec!["GET url", "HTTP 200", "[Asserts]", "status == 200"];
        assert!(matches!(
            get_document_context(&lines, 3),
            DocumentContext::InSection(ref s) if s == "[Asserts]"
        ));
    }

    #[test]
    fn doc_ctx_in_captures() {
        // Non-empty line inside [Captures] section (no blank line crossing)
        let lines = vec!["GET url", "HTTP 200", "[Captures]", "token: jsonpath"];
        assert!(matches!(
            get_document_context(&lines, 3),
            DocumentContext::InSection(ref s) if s == "[Captures]"
        ));
    }

    #[test]
    fn doc_ctx_between_entries() {
        let lines = vec!["GET url", "HTTP 200", "", ""];
        assert!(matches!(
            get_document_context(&lines, 3),
            DocumentContext::BetweenEntries
        ));
    }

    #[test]
    fn doc_ctx_in_options() {
        let lines = vec!["GET url", "[Options]", ""];
        assert!(matches!(
            get_document_context(&lines, 2),
            DocumentContext::InSection(ref s) if s == "[Options]"
        ));
    }

    #[test]
    fn doc_ctx_after_headers() {
        let lines = vec!["GET url", "Content-Type: json", ""];
        assert!(matches!(
            get_document_context(&lines, 2),
            DocumentContext::AfterRequestLine
        ));
    }

    #[test]
    fn doc_ctx_multiple_entries() {
        // Empty line after second response -> BetweenEntries (crossed empty line)
        let lines = vec!["GET url1", "HTTP 200", "", "GET url2", "HTTP 201", ""];
        assert!(matches!(
            get_document_context(&lines, 5),
            DocumentContext::BetweenEntries
        ));
    }

    #[test]
    fn doc_ctx_multiple_entries_no_blank() {
        // Non-empty content right after second HTTP response -> AfterResponseLine
        let lines = vec![
            "GET url1",
            "HTTP 200",
            "",
            "GET url2",
            "HTTP 201",
            "[Asserts]",
        ];
        assert!(matches!(
            get_document_context(&lines, 4),
            DocumentContext::AfterResponseLine
        ));
    }

    #[test]
    fn doc_ctx_in_query() {
        let lines = vec!["GET url", "[Query]", ""];
        assert!(matches!(
            get_document_context(&lines, 2),
            DocumentContext::InSection(ref s) if s == "[Query]"
        ));
    }

    // ========================================================================
    // 2D. Body Detection
    // ========================================================================

    #[test]
    fn body_not_started_after_method() {
        let lines = vec!["GET url", ""];
        assert_eq!(has_body_started(&lines, 1), (false, None));
    }

    #[test]
    fn body_started_json() {
        let lines = vec!["POST url", "{", ""];
        assert_eq!(has_body_started(&lines, 2), (true, Some("json")));
    }

    #[test]
    fn body_started_xml() {
        let lines = vec!["POST url", "<root>", ""];
        assert_eq!(has_body_started(&lines, 2), (true, Some("xml")));
    }

    #[test]
    fn body_started_file() {
        let lines = vec!["POST url", "file,path;", ""];
        assert_eq!(has_body_started(&lines, 2), (true, Some("file")));
    }

    #[test]
    fn body_not_started_header_only() {
        let lines = vec!["POST url", "Content-Type: json", ""];
        assert_eq!(has_body_started(&lines, 2), (false, None));
    }

    #[test]
    fn body_not_started_after_response() {
        let lines = vec!["POST url", "HTTP 200", ""];
        assert_eq!(has_body_started(&lines, 2), (false, None));
    }

    #[test]
    fn body_started_raw_string() {
        let lines = vec!["POST url", "```", ""];
        assert_eq!(has_body_started(&lines, 2), (true, Some("raw")));
    }

    #[test]
    fn body_not_started_with_section() {
        let lines = vec!["POST url", "[Options]", "verbose: true", ""];
        assert_eq!(has_body_started(&lines, 3), (false, None));
    }

    // ========================================================================
    // 2E. JSON Body Detection
    // ========================================================================

    #[test]
    fn json_body_inside_braces() {
        let lines = vec!["POST url", "{", "  \"name\": \"val\"", ""];
        assert!(is_in_json_body(&lines, 3));
    }

    #[test]
    fn json_body_after_close() {
        let lines = vec!["POST url", "{", "}", ""];
        assert!(!is_in_json_body(&lines, 3));
    }

    #[test]
    fn json_body_nested_object() {
        let lines = vec!["POST url", "{", "  \"obj\": {", ""];
        assert!(is_in_json_body(&lines, 3));
    }

    #[test]
    fn json_body_before_body() {
        let lines = vec!["POST url", ""];
        assert!(!is_in_json_body(&lines, 1));
    }

    #[test]
    fn json_body_skip_variables() {
        let lines = vec!["POST url", "{", "  \"x\": \"{{var}}\"", ""];
        assert!(is_in_json_body(&lines, 3));
    }

    #[test]
    fn json_body_skip_strings() {
        let lines = vec!["POST url", "{", "  \"x\": \"}\"", ""];
        assert!(is_in_json_body(&lines, 3));
    }

    // ========================================================================
    // 2F. JSON Key Detection
    // ========================================================================

    #[test]
    fn json_keys_empty_body() {
        let lines = vec!["{", ""];
        assert!(find_defined_json_keys(&lines, 1).is_empty());
    }

    #[test]
    fn json_keys_single() {
        let lines = vec!["{", "  \"name\": \"val\",", ""];
        assert_eq!(find_defined_json_keys(&lines, 2), vec!["name"]);
    }

    #[test]
    fn json_keys_multiple() {
        let lines = vec!["{", "  \"a\": 1,", "  \"b\": 2,", ""];
        let keys = find_defined_json_keys(&lines, 3);
        assert!(keys.contains(&"a".to_string()));
        assert!(keys.contains(&"b".to_string()));
    }

    #[test]
    fn json_keys_nested_excluded() {
        let lines = vec!["{", "  \"outer\": {", "    \"inner\": 1", "  },", ""];
        let keys = find_defined_json_keys(&lines, 4);
        assert!(keys.contains(&"outer".to_string()));
        assert!(!keys.contains(&"inner".to_string()));
    }

    #[test]
    fn json_keys_past_close() {
        let lines = vec!["{", "  \"a\": 1", "}", ""];
        assert!(find_defined_json_keys(&lines, 3).is_empty());
    }

    // ========================================================================
    // 2G. URL Detection
    // ========================================================================

    #[test]
    fn url_detect_simple() {
        let lines = vec!["GET https://api.com/users", ""];
        assert_eq!(
            find_current_entry_url(&lines, 1),
            Some("https://api.com/users".to_string())
        );
    }

    #[test]
    fn url_detect_with_headers() {
        let lines = vec!["POST {{host}}/api", "Content-Type: json", ""];
        assert_eq!(
            find_current_entry_url(&lines, 2),
            Some("{{host}}/api".to_string())
        );
    }

    #[test]
    fn url_detect_none_at_start() {
        let lines = vec!["# comment", ""];
        assert_eq!(find_current_entry_url(&lines, 1), None);
    }

    #[test]
    fn url_detect_skips_response() {
        let lines = vec!["GET url1", "HTTP 200", "GET url2", ""];
        assert_eq!(find_current_entry_url(&lines, 3), Some("url2".to_string()));
    }

    // ========================================================================
    // 2H. Schema Snippet Generation
    // ========================================================================

    #[test]
    fn snippet_string_basic() {
        let s = make_schema(json!({"type": "string"}));
        let result = s.generate_snippet(None);
        assert!(result.contains("${1:}"));
    }

    #[test]
    fn snippet_string_email_no_defaults() {
        let s = make_schema(json!({"type": "string", "format": "email"}));
        let result = s.generate_snippet(None);
        assert!(
            !result.contains("user@example.com"),
            "No hardcoded defaults without defaults file"
        );
        assert!(result.contains("${1:}"));
    }

    #[test]
    fn snippet_string_uri_no_defaults() {
        let s = make_schema(json!({"type": "string", "format": "uri"}));
        let result = s.generate_snippet(None);
        assert!(
            !result.contains("https://example.com"),
            "No hardcoded defaults without defaults file"
        );
        assert!(result.contains("${1:}"));
    }

    #[test]
    fn snippet_integer() {
        let s = make_schema(json!({"type": "integer"}));
        let result = s.generate_snippet(None);
        assert!(result.contains("${1:0}"));
    }

    #[test]
    fn snippet_boolean() {
        let s = make_schema(json!({"type": "boolean"}));
        let result = s.generate_snippet(None);
        assert!(result.contains("${1:true}"));
    }

    #[test]
    fn snippet_object_simple() {
        let s = make_schema(json!({"type": "object", "properties": {"name": {"type": "string"}}}));
        let result = s.generate_snippet(None);
        assert!(result.contains("\"name\""));
    }

    #[test]
    fn snippet_object_required_first() {
        let s = make_schema(json!({
            "type": "object",
            "properties": {"optional": {"type": "string"}, "required_field": {"type": "string"}},
            "required": ["required_field"]
        }));
        let result = s.generate_snippet(None);
        let req_pos = result.find("required_field").unwrap();
        let opt_pos = result.find("optional").unwrap();
        assert!(req_pos < opt_pos, "Required fields should come first");
    }

    #[test]
    fn snippet_with_example() {
        let s = make_schema(json!({"type": "string", "example": "hello"}));
        let result = s.generate_snippet(None);
        assert!(result.contains("hello"));
    }

    #[test]
    fn keys_written_after_the_cursor_and_arrays_count_as_defined() {
        let lines = vec![
            "POST http://x/pet",
            "{",
            "  \"name\": \"rex\",",
            "  ",
            "  \"photoUrls\": [",
            "    \"a\"",
            "  ],",
            "  \"category\": {\"id\": 1},",
            "  \"tags\": [{\"name\": \"x\"}]",
            "}",
            "HTTP 200",
        ];
        let mut keys = find_defined_json_keys(&lines, 3);
        keys.sort();
        assert_eq!(keys, vec!["category", "name", "photoUrls", "tags"]);
    }

    #[test]
    fn snippet_enum_is_a_choice_of_its_values() {
        let s = make_schema(json!({"type": "object", "properties": {
            "status": {"type": "string", "enum": ["available", "pending", "a,b"]},
            "one": {"type": "string", "enum": ["only"]}
        }}));
        let result = s.generate_snippet(None);
        assert!(
            result.contains(r#""status": "${2|available,pending,a\,b|}""#),
            "{result}"
        );
        assert!(
            result.contains(r#""one": "${1:only}""#) || result.contains(r#""one": "only""#),
            "{result}"
        );
    }

    #[test]
    fn snippet_with_default() {
        let s = make_schema(json!({"type": "boolean", "default": false}));
        let result = s.generate_snippet(None);
        assert!(result.contains("false"));
    }

    #[test]
    fn snippet_array() {
        let s = make_schema(json!({"type": "array", "items": {"type": "string"}}));
        let result = s.generate_snippet(None);
        assert!(result.contains("["));
        assert!(result.contains("]"));
    }

    #[test]
    fn snippet_nested_object() {
        let s = make_schema(json!({
            "type": "object",
            "properties": {
                "address": {
                    "type": "object",
                    "properties": {"city": {"type": "string"}}
                }
            }
        }));
        let result = s.generate_snippet(None);
        assert!(result.contains("\"address\""));
        assert!(result.contains("\"city\""));
    }

    #[test]
    fn snippet_colon_spacing() {
        let s = make_schema(json!({"type": "object", "properties": {"name": {"type": "string"}}}));
        let result = s.generate_snippet(None);
        assert!(result.contains("\": "), "Should have space after colon");
    }

    // ========================================================================
    // 2I. XML Validation
    // ========================================================================

    #[test]
    fn xml_body_variables_are_flagged_as_not_filled() {
        let src = "POST http://x/orders\n<order id=\"{{order_id}}\">\n  <note>{{note}}</note>\n</order>\n";
        let lines: Vec<&str> = src.lines().collect();
        let xml = "<order id=\"{{order_id}}\">\n  <note>{{note}}</note>\n</order>";
        let d = xml_template_hints(xml, 1, &lines);
        assert_eq!(d.len(), 2);
        assert_eq!(
            d[0].range.start,
            Position {
                line: 1,
                character: 11
            }
        );
        assert_eq!(
            d[0].range.end,
            Position {
                line: 1,
                character: 23
            }
        );
        assert_eq!(d[1].range.start.line, 2);
        assert_eq!(d[0].severity, Some(DiagnosticSeverity::WARNING));
    }

    #[test]
    fn xml_valid() {
        assert!(validate_xml_syntax("<root><child/></root>").is_ok());
    }

    #[test]
    fn xml_unclosed_tag() {
        // quick_xml tolerates unclosed tags at EOF; use a clearly malformed construct instead
        assert!(validate_xml_syntax("<root><child></root>").is_err());
    }

    #[test]
    fn xml_mismatched_tags() {
        assert!(validate_xml_syntax("<root></child>").is_err());
    }

    #[test]
    fn xml_empty_string() {
        assert!(validate_xml_syntax("").is_ok());
    }

    // ========================================================================
    // 2J. Example JSON Generation
    // ========================================================================

    #[test]
    fn example_json_simple() {
        let s = make_schema(
            json!({"type": "object", "properties": {"title": {"type": "string"}, "userId": {"type": "integer"}}, "required": ["title", "userId"]}),
        );
        let result = s.generate_example_json(None);
        let parsed: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert!(parsed.is_object());
    }

    #[test]
    fn example_json_nested() {
        let s = make_schema(
            json!({"type": "object", "properties": {"name": {"type": "string"}, "address": {"type": "object", "properties": {"city": {"type": "string"}}}}}),
        );
        let result = s.generate_example_json(None);
        let parsed: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert!(parsed.get("address").unwrap().is_object());
    }

    #[test]
    fn example_json_with_defaults() {
        let s = make_schema(
            json!({"type": "object", "properties": {"active": {"type": "boolean", "default": false}}}),
        );
        let result = s.generate_example_json(None);
        let parsed: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(
            parsed.get("active").unwrap(),
            &serde_json::Value::Bool(false)
        );
    }

    // ========================================================================
    // 2K-pre. Type Defaults (lookup_type_default, generate with defaults)
    // ========================================================================

    #[test]
    fn type_default_lookup_format_match() {
        let mut map = serde_json::Map::new();
        map.insert(
            "string:email".to_string(),
            serde_json::json!("custom@test.com"),
        );
        map.insert("string".to_string(), serde_json::json!("fallback"));
        let result = lookup_type_default(Some(&map), "string", Some("email"));
        assert_eq!(result, Some(&serde_json::json!("custom@test.com")));
    }

    #[test]
    fn type_default_lookup_type_only() {
        let mut map = serde_json::Map::new();
        map.insert("string".to_string(), serde_json::json!("plain"));
        let result = lookup_type_default(Some(&map), "string", None);
        assert_eq!(result, Some(&serde_json::json!("plain")));
    }

    #[test]
    fn type_default_lookup_format_fallback_to_type() {
        let mut map = serde_json::Map::new();
        map.insert("string".to_string(), serde_json::json!("fallback"));
        // No "string:hostname" key, should fall back to "string"
        let result = lookup_type_default(Some(&map), "string", Some("hostname"));
        assert_eq!(result, Some(&serde_json::json!("fallback")));
    }

    #[test]
    fn type_default_lookup_no_match() {
        let mut map = serde_json::Map::new();
        map.insert("integer".to_string(), serde_json::json!(42));
        let result = lookup_type_default(Some(&map), "string", None);
        assert_eq!(result, None);
    }

    #[test]
    fn type_default_lookup_none_defaults() {
        let result = lookup_type_default(None, "string", Some("email"));
        assert_eq!(result, None);
    }

    #[test]
    fn snippet_with_type_defaults_email() {
        let mut map = serde_json::Map::new();
        map.insert(
            "string:email".to_string(),
            serde_json::json!("admin@corp.com"),
        );
        let s = make_schema(json!({"type": "string", "format": "email"}));
        let result = s.generate_snippet(Some(&map));
        assert!(
            result.contains("admin@corp.com"),
            "Custom email default should be used"
        );
    }

    #[test]
    fn snippet_with_type_defaults_integer() {
        let mut map = serde_json::Map::new();
        map.insert("integer".to_string(), serde_json::json!(42));
        let s = make_schema(json!({"type": "integer"}));
        let result = s.generate_snippet(Some(&map));
        assert!(
            result.contains("42"),
            "Custom integer default should be used"
        );
    }

    #[test]
    fn example_json_with_type_defaults() {
        let mut map = serde_json::Map::new();
        map.insert(
            "string:email".to_string(),
            serde_json::json!("admin@corp.com"),
        );
        let s = make_schema(
            json!({"type": "object", "properties": {"email": {"type": "string", "format": "email"}}}),
        );
        let result = s.generate_example_json(Some(&map));
        let parsed: serde_json::Value = serde_json::from_str(&result).unwrap();
        assert_eq!(parsed.get("email").unwrap(), "admin@corp.com");
    }

    // ========================================================================
    // 2K. Static Helper Functions
    // ========================================================================

    #[test]
    fn http_method_get() {
        assert!(is_http_method_line("GET https://example.com"));
    }

    #[test]
    fn http_method_post() {
        assert!(is_http_method_line("POST https://example.com"));
    }

    #[test]
    fn not_http_method() {
        assert!(!is_http_method_line("Content-Type: application/json"));
    }

    #[test]
    fn not_method_no_space() {
        assert!(!is_http_method_line("GETx"));
    }

    #[test]
    fn hash_deterministic() {
        assert_eq!(compute_content_hash("hello"), compute_content_hash("hello"));
    }

    #[test]
    fn hash_different() {
        assert_ne!(compute_content_hash("hello"), compute_content_hash("world"));
    }

    // ========================================================================
    // 3. Integration Tests — LSP Autocomplete, Dotenv, and Schema Completion
    // ========================================================================

    fn pos(line: u32, character: u32) -> Position {
        Position { line, character }
    }

    // -- Schema factory functions --

    fn petstore_pet_schema() -> LoadedSchema {
        make_schema(json!({
            "type": "object",
            "x-url": "**/pet",
            "x-content-type": "application/json",
            "required": ["name", "photoUrls"],
            "properties": {
                "id": { "type": "integer", "format": "int64" },
                "name": { "type": "string", "example": "doggie" },
                "category": {
                    "type": "object",
                    "properties": {
                        "id": { "type": "integer" },
                        "name": { "type": "string" }
                    }
                },
                "photoUrls": {
                    "type": "array",
                    "items": { "type": "string" }
                },
                "tags": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "id": { "type": "integer" },
                            "name": { "type": "string" }
                        }
                    }
                },
                "status": {
                    "type": "string",
                    "enum": ["available", "pending", "sold"]
                }
            }
        }))
    }

    fn train_booking_schema() -> LoadedSchema {
        make_schema(json!({
            "type": "object",
            "x-url": "**/bookings",
            "x-content-type": "application/json",
            "required": ["trip_id", "passenger_name"],
            "properties": {
                "trip_id": { "type": "string", "format": "uuid" },
                "passenger_name": { "type": "string" },
                "has_bicycle": { "type": "boolean", "default": false },
                "has_dog": { "type": "boolean", "default": false }
            }
        }))
    }

    fn train_payment_schema() -> LoadedSchema {
        make_schema(json!({
            "type": "object",
            "x-url": "**/bookings/*/payment",
            "x-content-type": "application/json",
            "required": ["amount", "currency", "source"],
            "properties": {
                "amount": { "type": "number" },
                "currency": { "type": "string", "enum": ["USD", "EUR", "GBP"] },
                "source": { "type": "string", "enum": ["card", "bank_account"] },
                "card_number": { "type": "string" },
                "exp_month": { "type": "integer", "minimum": 1 },
                "exp_year": { "type": "integer", "minimum": 2024 },
                "cvc": { "type": "string" }
            }
        }))
    }

    fn museum_event_schema() -> LoadedSchema {
        make_schema(json!({
            "type": "object",
            "x-url": "**/special-events",
            "x-content-type": "application/json",
            "required": ["name", "location", "eventType", "price"],
            "properties": {
                "name": { "type": "string", "example": "Mona Lisa Exclusive Viewing" },
                "location": { "type": "string", "example": "West Wing Gallery" },
                "eventType": { "type": "string", "enum": ["event", "exhibition", "workshop"] },
                "price": { "type": "number", "example": 25.0 },
                "description": { "type": "string" },
                "dates": {
                    "type": "array",
                    "items": {
                        "type": "object",
                        "properties": {
                            "startDate": { "type": "string", "format": "date-time" },
                            "endDate": { "type": "string", "format": "date-time" }
                        }
                    }
                }
            }
        }))
    }

    fn museum_ticket_schema() -> LoadedSchema {
        make_schema(json!({
            "type": "object",
            "x-url": "**/tickets",
            "x-content-type": "application/json",
            "required": ["ticketType", "ticketDate", "eventId"],
            "properties": {
                "ticketType": { "type": "string", "enum": ["general", "member", "student", "senior"] },
                "ticketDate": { "type": "string", "format": "date" },
                "email": { "type": "string", "format": "email" },
                "eventId": { "type": "string", "format": "uuid" },
                "phone": { "type": "string" }
            }
        }))
    }

    // ========================================================================
    // 3A. Pass 5 — Edge Cases and Error Scenarios
    // ========================================================================

    // -- Empty/Minimal Files --

    #[test]
    fn pass5_completely_empty() {
        assert!(matches!(
            get_completion_context("", pos(0, 0)),
            CompletionContext::LineStart
        ));
    }

    #[test]
    fn pass5_single_newline() {
        assert!(matches!(
            get_completion_context("\n", pos(1, 0)),
            CompletionContext::LineStart
        ));
    }

    #[test]
    fn pass5_only_whitespace() {
        assert!(matches!(
            get_completion_context("   ", pos(0, 3)),
            CompletionContext::LineStart
        ));
    }

    #[test]
    fn pass5_only_comment() {
        assert!(matches!(
            get_completion_context("# just a comment", pos(0, 17)),
            CompletionContext::General
        ));
    }

    #[test]
    fn pass5_multiple_comments() {
        assert!(matches!(
            get_completion_context("# one\n# two\n# three\n", pos(3, 0)),
            CompletionContext::LineStart
        ));
    }

    // -- Incomplete Entries --

    #[test]
    fn pass5_method_no_url() {
        assert!(matches!(
            get_completion_context("GET", pos(0, 3)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass5_method_lowercase() {
        assert!(matches!(
            get_completion_context("get ", pos(0, 4)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass5_partial_method() {
        assert!(matches!(
            get_completion_context("GE", pos(0, 2)),
            CompletionContext::LineStart
        ));
    }

    #[test]
    fn pass5_partial_del() {
        assert!(matches!(
            get_completion_context("DE", pos(0, 2)),
            CompletionContext::LineStart
        ));
    }

    #[test]
    fn pass5_http_only() {
        assert!(matches!(
            get_completion_context("HTTP", pos(0, 4)),
            CompletionContext::HttpVersion
        ));
    }

    #[test]
    fn pass5_http_slash() {
        assert!(matches!(
            get_completion_context("HTTP/", pos(0, 5)),
            CompletionContext::HttpVersion
        ));
    }

    #[test]
    fn pass5_http_space_no_status() {
        assert!(matches!(
            get_completion_context("HTTP ", pos(0, 5)),
            CompletionContext::HttpStatus
        ));
    }

    #[test]
    fn pass5_incomplete_url() {
        assert!(matches!(
            get_completion_context("POST https://ex", pos(0, 15)),
            CompletionContext::MethodUrl
        ));
    }

    // -- Malformed JSON Bodies --

    #[test]
    fn pass5_unclosed_brace() {
        let content = "POST url\n{\n  \"key\": 1\n";
        assert!(matches!(
            get_completion_context(content, pos(3, 0)),
            CompletionContext::JsonBody
        ));
    }

    #[test]
    fn pass5_nested_open() {
        let content = "POST url\n{\n  \"obj\": {\n";
        assert!(matches!(
            get_completion_context(content, pos(3, 0)),
            CompletionContext::JsonBody
        ));
    }

    #[test]
    fn pass5_nested_close_outer_open() {
        let content = "POST url\n{\n  \"obj\": {\n  },\n";
        assert!(matches!(
            get_completion_context(content, pos(4, 0)),
            CompletionContext::JsonBody
        ));
    }

    #[test]
    fn pass5_array_in_body() {
        let content = "POST url\n{\n  \"arr\": [\n";
        assert!(matches!(
            get_completion_context(content, pos(3, 0)),
            CompletionContext::General
        ));
    }

    #[test]
    fn pass5_string_with_brace() {
        let content = "POST url\n{\n  \"x\": \"}\"\n";
        assert!(matches!(
            get_completion_context(content, pos(3, 0)),
            CompletionContext::JsonBody
        ));
    }

    #[test]
    fn pass5_variable_in_body() {
        let content = "POST url\n{\n  \"x\": \"{{var}}\"\n";
        assert!(matches!(
            get_completion_context(content, pos(3, 0)),
            CompletionContext::JsonBody
        ));
    }

    #[test]
    fn pass5_empty_json_body() {
        let content = "POST url\n{\n";
        assert!(matches!(
            get_completion_context(content, pos(2, 0)),
            CompletionContext::JsonBody
        ));
    }

    #[test]
    fn pass5_json_then_get() {
        let content = "POST url\n{\n}\nGET ";
        assert!(matches!(
            get_completion_context(content, pos(3, 4)),
            CompletionContext::MethodUrl
        ));
    }

    // -- Body Detection Edge Cases --

    #[test]
    fn pass5_get_with_body() {
        let content = "GET url\n{";
        assert!(matches!(
            get_completion_context(content, pos(1, 1)),
            CompletionContext::JsonBodyStart
        ));
    }

    #[test]
    fn pass5_no_body_header_only() {
        let content = "POST url\nContent-Type: json\n";
        assert!(matches!(
            get_completion_context(content, pos(2, 0)),
            CompletionContext::AfterRequest
        ));
    }

    #[test]
    fn pass5_second_brace_after_close() {
        // body_started=true and body_type=Some("json") → JsonBody via fallback at line 1430
        let content = "POST url\n{\n}\n{";
        assert!(matches!(
            get_completion_context(content, pos(3, 1)),
            CompletionContext::JsonBody
        ));
    }

    #[test]
    fn pass5_xml_body_start() {
        let content = "POST url\n<";
        assert!(matches!(
            get_completion_context(content, pos(1, 1)),
            CompletionContext::XmlBodyStart
        ));
    }

    #[test]
    fn pass5_raw_string_body() {
        let content = "POST url\n`";
        assert!(matches!(
            get_completion_context(content, pos(1, 1)),
            CompletionContext::RawStringBody
        ));
    }

    #[test]
    fn pass5_file_body() {
        let content = "POST url\nfile,";
        assert!(matches!(
            get_completion_context(content, pos(1, 5)),
            CompletionContext::FileBody
        ));
    }

    #[test]
    fn pass5_base64_body() {
        let content = "POST url\nbase64,";
        assert!(matches!(
            get_completion_context(content, pos(1, 7)),
            CompletionContext::InlineBytes
        ));
    }

    #[test]
    fn pass5_hex_body() {
        let content = "POST url\nhex,";
        assert!(matches!(
            get_completion_context(content, pos(1, 4)),
            CompletionContext::InlineBytes
        ));
    }

    #[test]
    fn pass5_brace_after_options_section() {
        // { after [Options] section: InSection context → JsonBody via is_in_json_body fallback
        let content = "POST url\n[Options]\nverbose: true\n{";
        assert!(matches!(
            get_completion_context(content, pos(3, 1)),
            CompletionContext::JsonBody
        ));
    }

    #[test]
    fn pass5_double_brace_line_start_after_req() {
        // {{ at line start: suppressed, falls to General (no completions)
        let content = "POST url\n{{";
        assert!(matches!(
            get_completion_context(content, pos(1, 2)),
            CompletionContext::General
        ));
    }

    #[test]
    fn pass5_has_body_json() {
        let lines = vec!["POST url", "{", "  \"key\": 1", ""];
        assert_eq!(has_body_started(&lines, 3), (true, Some("json")));
    }

    // -- Multi-Entry Tests --

    #[test]
    fn pass5_second_entry() {
        let content = "GET url\nHTTP 200\n\nPOST ";
        assert!(matches!(
            get_completion_context(content, pos(3, 5)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass5_after_asserts_blank() {
        let content = "GET url\nHTTP 200\n[Asserts]\nstatus == 200\n\n";
        assert!(matches!(
            get_completion_context(content, pos(4, 0)),
            CompletionContext::LineStart
        ));
    }

    #[test]
    fn pass5_response_after_request() {
        let content = "GET url\nHTTP";
        assert!(matches!(
            get_completion_context(content, pos(1, 4)),
            CompletionContext::HttpVersion
        ));
    }

    #[test]
    fn pass5_three_entries() {
        let content = "GET a\nHTTP 200\n\nPOST b\nHTTP 201\n\nDELETE ";
        assert!(matches!(
            get_completion_context(content, pos(6, 7)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass5_url_isolation_entry1() {
        let lines = vec!["GET url1", "{", "", ""];
        assert_eq!(find_current_entry_url(&lines, 1), Some("url1".to_string()));
    }

    #[test]
    fn pass5_url_isolation_entry2() {
        let lines = vec!["GET url1", "HTTP 200", "", "POST url2", "{", ""];
        assert_eq!(find_current_entry_url(&lines, 4), Some("url2".to_string()));
    }

    #[test]
    fn pass5_url_isolation_entry3() {
        let lines = vec![
            "GET url1",
            "HTTP 200",
            "",
            "POST url2",
            "HTTP 201",
            "",
            "DELETE url3",
            "",
        ];
        assert_eq!(find_current_entry_url(&lines, 7), Some("url3".to_string()));
    }

    // -- Variable Edge Cases --

    #[test]
    fn pass5_brace_in_header() {
        let content = "GET url\nAuth: {";
        assert!(matches!(
            get_completion_context(content, pos(1, 7)),
            CompletionContext::VariableAfterSingleBrace
        ));
    }

    #[test]
    fn pass5_double_brace_in_header() {
        let content = "GET url\nAuth: {{";
        assert!(matches!(
            get_completion_context(content, pos(1, 8)),
            CompletionContext::VariableAfterDoubleBrace
        ));
    }

    #[test]
    fn pass5_brace_mid_url() {
        // Method check fires before variable check → MethodUrl
        let content = "GET {{host}}/api/{{";
        assert!(matches!(
            get_completion_context(content, pos(0, 19)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass5_brace_at_url_start() {
        // Method check fires before variable check → MethodUrl
        let content = "GET {{";
        assert!(matches!(
            get_completion_context(content, pos(0, 6)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass5_brace_line_start_standalone() {
        // {{ at very start: suppressed, falls to General (no completions)
        let content = "{{";
        assert!(matches!(
            get_completion_context(content, pos(0, 2)),
            CompletionContext::General
        ));
    }

    // -- JSON Key & Body Helper Tests --

    #[test]
    fn pass5_keys_empty_body() {
        let lines = vec!["{", ""];
        assert!(find_defined_json_keys(&lines, 1).is_empty());
    }

    #[test]
    fn pass5_keys_nested_excluded() {
        let lines = vec!["{", "  \"outer\": {", "    \"inner\": 1", "  },", ""];
        let keys = find_defined_json_keys(&lines, 4);
        assert!(keys.contains(&"outer".to_string()));
        assert!(!keys.contains(&"inner".to_string()));
    }

    #[test]
    fn pass5_keys_after_close() {
        let lines = vec!["{", "  \"a\": 1", "}", ""];
        assert!(find_defined_json_keys(&lines, 3).is_empty());
    }

    #[test]
    fn pass5_keys_with_variable() {
        let lines = vec!["{", "  \"id\": {{var}}", ""];
        let keys = find_defined_json_keys(&lines, 2);
        assert!(keys.contains(&"id".to_string()));
    }

    #[test]
    fn pass5_json_body_multiple_entries() {
        // Second entry's body independent of first
        let lines = vec!["POST url1", "{", "}", "", "POST url2", "{", ""];
        assert!(is_in_json_body(&lines, 6));
    }

    #[test]
    fn pass5_json_body_escaped_quote() {
        // String with \" → tracking correct
        let lines = vec!["POST url", "{", "  \"x\": \"a\\\"b\"", ""];
        assert!(is_in_json_body(&lines, 3));
    }

    // ========================================================================
    // 3B. Pass 4 — Mixed Workflow: Variables, Headers, Sections
    // ========================================================================

    // -- Header Value Context Tests --

    #[test]
    fn pass4_content_type() {
        let content = "POST url\nContent-Type: ";
        assert!(matches!(
            get_completion_context(content, pos(1, 14)),
            CompletionContext::ContentTypeValue
        ));
    }

    #[test]
    fn pass4_accept() {
        let content = "GET url\nAccept: ";
        assert!(matches!(
            get_completion_context(content, pos(1, 8)),
            CompletionContext::ContentTypeValue
        ));
    }

    #[test]
    fn pass4_accept_encoding() {
        let content = "GET url\nAccept-Encoding: ";
        assert!(matches!(
            get_completion_context(content, pos(1, 17)),
            CompletionContext::AcceptEncodingValue
        ));
    }

    #[test]
    fn pass4_cache_control() {
        let content = "GET url\nCache-Control: ";
        assert!(matches!(
            get_completion_context(content, pos(1, 15)),
            CompletionContext::CacheControlValue
        ));
    }

    #[test]
    fn pass4_authorization() {
        let content = "GET url\nAuthorization: ";
        assert!(matches!(
            get_completion_context(content, pos(1, 15)),
            CompletionContext::AuthorizationValue
        ));
    }

    #[test]
    fn pass4_connection() {
        let content = "GET url\nConnection: ";
        assert!(matches!(
            get_completion_context(content, pos(1, 12)),
            CompletionContext::ConnectionValue
        ));
    }

    #[test]
    fn pass4_accept_language() {
        let content = "GET url\nAccept-Language: ";
        assert!(matches!(
            get_completion_context(content, pos(1, 17)),
            CompletionContext::AcceptLanguageValue
        ));
    }

    #[test]
    fn pass4_content_disposition() {
        let content = "GET url\nContent-Disposition: ";
        assert!(matches!(
            get_completion_context(content, pos(1, 21)),
            CompletionContext::ContentDispositionValue
        ));
    }

    #[test]
    fn pass4_unknown_header() {
        let content = "GET url\nX-Custom: ";
        assert!(matches!(
            get_completion_context(content, pos(1, 10)),
            CompletionContext::General
        ));
    }

    #[test]
    fn pass4_content_encoding() {
        let content = "GET url\nContent-Encoding: ";
        assert!(matches!(
            get_completion_context(content, pos(1, 18)),
            CompletionContext::AcceptEncodingValue
        ));
    }

    #[test]
    fn pass4_auth_with_bearer_var() {
        let content = "GET url\nAuthorization: Bearer {{";
        assert!(matches!(
            get_completion_context(content, pos(1, 30)),
            CompletionContext::VariableAfterDoubleBrace
        ));
    }

    #[test]
    fn pass4_accept_typing_value() {
        let content = "GET url\nAccept: application/";
        assert!(matches!(
            get_completion_context(content, pos(1, 20)),
            CompletionContext::ContentTypeValue
        ));
    }

    // -- Section Context Tests --

    #[test]
    fn pass4_query_section() {
        let content = "GET url\n[Query]\n";
        assert!(matches!(
            get_completion_context(content, pos(2, 0)),
            CompletionContext::InQueryParams
        ));
    }

    #[test]
    fn pass4_query_string_params() {
        let content = "GET url\n[QueryStringParams]\n";
        assert!(matches!(
            get_completion_context(content, pos(2, 0)),
            CompletionContext::InQueryParams
        ));
    }

    #[test]
    fn pass4_form_section() {
        let content = "POST url\n[Form]\n";
        assert!(matches!(
            get_completion_context(content, pos(2, 0)),
            CompletionContext::InFormParams
        ));
    }

    #[test]
    fn pass4_form_params() {
        let content = "POST url\n[FormParams]\n";
        assert!(matches!(
            get_completion_context(content, pos(2, 0)),
            CompletionContext::InFormParams
        ));
    }

    #[test]
    fn pass4_multipart_section() {
        let content = "POST url\n[Multipart]\n";
        assert!(matches!(
            get_completion_context(content, pos(2, 0)),
            CompletionContext::InMultipart
        ));
    }

    #[test]
    fn pass4_multipart_data() {
        let content = "POST url\n[MultipartFormData]\n";
        assert!(matches!(
            get_completion_context(content, pos(2, 0)),
            CompletionContext::InMultipart
        ));
    }

    #[test]
    fn pass4_basicauth_section() {
        let content = "GET url\n[BasicAuth]\n";
        assert!(matches!(
            get_completion_context(content, pos(2, 0)),
            CompletionContext::InBasicAuth
        ));
    }

    #[test]
    fn pass4_cookies_section() {
        let content = "GET url\n[Cookies]\n";
        assert!(matches!(
            get_completion_context(content, pos(2, 0)),
            CompletionContext::InCookies
        ));
    }

    #[test]
    fn pass4_options_section() {
        let content = "GET url\n[Options]\n";
        assert!(matches!(
            get_completion_context(content, pos(2, 0)),
            CompletionContext::InOptions
        ));
    }

    #[test]
    fn a_partly_typed_section_name_is_still_a_section() {
        for (content, col) in [
            ("GET url\n[Qu]", 3),
            ("GET url\n[Qu", 3),
            ("GET url\nHTTP 200\n[As]", 3),
        ] {
            let line = content.lines().count() as u32 - 1;
            assert!(
                matches!(
                    get_completion_context(content, pos(line, col)),
                    CompletionContext::Section
                ),
                "{content:?}"
            );
        }
    }

    #[test]
    fn an_inline_query_value_that_needs_encoding_is_flagged() {
        let mut vars = HashMap::new();
        for (name, value) in [
            ("user", "o'brien x"),
            ("limit", "10"),
            ("cuid", "<captured>"),
        ] {
            let mut info = VariableInfo::new();
            info.add_source(VariableLocation {
                uri: Url::parse("file:///p/.hurl/.env").unwrap(),
                line: 0,
                column: 0,
                value: value.to_string(),
                source: VariableSource::EnvFile,
                file_name: ".env".to_string(),
                level: 0,
            });
            vars.insert(name.to_string(), info);
        }
        let lines = [
            "GET {{host}}/pets?b={{user}}&limit={{limit}}",
            "b: {{user}}",
            "GET {{user}}/x",
            // A capture's value is unknown until the run.
            "GET {{host}}/x?u={{cuid}}",
        ];
        let d = inline_query_diagnostics(&lines, &vars);
        assert_eq!(d.len(), 1, "{d:?}");
        assert_eq!(d[0].range.start, pos(0, 20));
        assert_eq!(d[0].range.end, pos(0, 28));
        assert!(d[0].message.contains("[Query]"));
    }

    #[test]
    fn folds_requests_sections_and_responses() {
        let content = "# @name a\nGET {{host}}/a\nAccept: x\nHTTP 200\n[Asserts]\nstatus == 200\njsonpath \"$.a\" == 1\n\n# @name b\nPOST {{host}}/b\n{\n  \"x\": 1\n}\nHTTP 201\n";
        let f: Vec<(u32, u32)> = folding_ranges(content)
            .iter()
            .map(|r| (r.start_line, r.end_line))
            .collect();
        assert!(f.contains(&(1, 6)), "request a: {f:?}");
        assert!(f.contains(&(4, 6)), "[Asserts]: {f:?}");
        assert!(f.contains(&(3, 6)), "response: {f:?}");
        assert!(
            f.contains(&(9, 13)),
            "request b without the next comments: {f:?}"
        );
    }

    #[test]
    fn quick_fixes_change_a_misspelled_variable_and_an_older_name() {
        let uri = Url::parse("file:///p/a.hurl").unwrap();
        let lines = ["GET {{hots}}/a", "jsonpath \"$.a\" decode \"utf-8\""];
        let diags = vec![
            Diagnostic {
                range: Range {
                    start: pos(0, 4),
                    end: pos(0, 12),
                },
                message: "Variable `hots` is used but not defined.".into(),
                ..Default::default()
            },
            Diagnostic {
                range: Range {
                    start: pos(1, 15),
                    end: pos(1, 21),
                },
                message: "`decode` is an older name of the `charsetDecode` filter.".into(),
                ..Default::default()
            },
        ];
        let known = vec!["host".to_string(), "token".to_string()];
        let actions = quick_fixes(&uri, &lines, &diags, &known);
        let titles: Vec<String> = actions
            .iter()
            .map(|a| match a {
                CodeActionOrCommand::CodeAction(c) => c.title.clone(),
                CodeActionOrCommand::Command(c) => c.title.clone(),
            })
            .collect();
        assert_eq!(
            titles,
            vec!["Change to {{host}}", "Change to charsetDecode"]
        );
        let CodeActionOrCommand::CodeAction(fix) = &actions[0] else {
            panic!()
        };
        let edits = &fix.edit.as_ref().unwrap().changes.as_ref().unwrap()[&uri];
        assert_eq!(edits[0].range.start, pos(0, 6));
        assert_eq!(edits[0].range.end, pos(0, 10));
        assert_eq!(edits[0].new_text, "host");
    }

    #[test]
    fn finds_hook_comments_right_above_a_request() {
        let lines = [
            "GET {{host}}/a",
            "HTTP 200",
            "",
            "# @name b",
            "# @after check.js",
            "GET {{host}}/b",
            "HTTP *",
        ];
        assert!(hook_comment_above(&lines, 5, "after"));
        assert!(!hook_comment_above(&lines, 5, "before"));
        assert!(!hook_comment_above(&lines, 0, "after"));
    }

    #[test]
    fn pass4_section_bracket_alone() {
        let content = "POST url\n[";
        assert!(matches!(
            get_completion_context(content, pos(1, 1)),
            CompletionContext::Section
        ));
    }

    #[test]
    fn pass4_section_bracket_after_header() {
        let content = "POST url\nheader: val\n[";
        assert!(matches!(
            get_completion_context(content, pos(2, 1)),
            CompletionContext::Section
        ));
    }

    #[test]
    fn pass4_multipart_file() {
        let content = "POST url\n[Multipart]\navatar: file,";
        assert!(matches!(
            get_completion_context(content, pos(2, 14)),
            CompletionContext::FileBody
        ));
    }

    #[test]
    fn pass4_form_var() {
        let content = "POST url\n[Form]\nemail: {{";
        assert!(matches!(
            get_completion_context(content, pos(2, 10)),
            CompletionContext::VariableAfterDoubleBrace
        ));
    }

    #[test]
    fn pass4_basicauth_var() {
        let content = "GET url\n[BasicAuth]\nadmin: {{";
        assert!(matches!(
            get_completion_context(content, pos(2, 9)),
            CompletionContext::VariableAfterDoubleBrace
        ));
    }

    // -- Multi-Entry URL Isolation Tests --

    #[test]
    fn pass4_url_from_post_body() {
        let lines = vec!["POST https://api.com/users", "Content-Type: json", "{", ""];
        assert_eq!(
            find_current_entry_url(&lines, 3),
            Some("https://api.com/users".to_string())
        );
    }

    #[test]
    fn pass4_url_from_get_headers() {
        let lines = vec!["GET https://api.com/items", "Accept: json", ""];
        assert_eq!(
            find_current_entry_url(&lines, 2),
            Some("https://api.com/items".to_string())
        );
    }

    #[test]
    fn pass4_url_from_put_form() {
        let lines = vec!["PUT https://api.com/settings", "[Form]", "key: val", ""];
        assert_eq!(
            find_current_entry_url(&lines, 3),
            Some("https://api.com/settings".to_string())
        );
    }

    #[test]
    fn pass4_url_from_multipart() {
        let lines = vec![
            "POST https://api.com/upload",
            "[Multipart]",
            "file: file,path.txt",
            "",
        ];
        assert_eq!(
            find_current_entry_url(&lines, 3),
            Some("https://api.com/upload".to_string())
        );
    }

    #[test]
    fn pass4_url_from_basicauth() {
        let lines = vec![
            "GET https://api.com/protected",
            "[BasicAuth]",
            "admin: secret",
            "",
        ];
        assert_eq!(
            find_current_entry_url(&lines, 3),
            Some("https://api.com/protected".to_string())
        );
    }

    #[test]
    fn pass4_url_from_cookies() {
        let lines = vec![
            "GET https://api.com/session",
            "[Cookies]",
            "sid: abc123",
            "",
        ];
        assert_eq!(
            find_current_entry_url(&lines, 3),
            Some("https://api.com/session".to_string())
        );
    }

    #[test]
    fn pass4_url_skips_response() {
        let lines = vec!["GET url1", "HTTP 200", "GET url2", ""];
        assert_eq!(find_current_entry_url(&lines, 3), Some("url2".to_string()));
    }

    #[test]
    fn pass4_url_none_at_start() {
        let lines = vec!["# comment", ""];
        assert_eq!(find_current_entry_url(&lines, 1), None);
    }

    // -- Variable Position Tests --

    #[test]
    fn pass4_var_in_url() {
        // Method check fires before variable check → MethodUrl
        let content = "GET {{";
        assert!(matches!(
            get_completion_context(content, pos(0, 6)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass4_var_in_header_value() {
        let content = "GET url\nX-Token: {{";
        assert!(matches!(
            get_completion_context(content, pos(1, 12)),
            CompletionContext::VariableAfterDoubleBrace
        ));
    }

    #[test]
    fn pass4_var_in_query() {
        let content = "GET url\n[Query]\npage: {{";
        assert!(matches!(
            get_completion_context(content, pos(2, 9)),
            CompletionContext::VariableAfterDoubleBrace
        ));
    }

    #[test]
    fn pass4_var_in_cookie() {
        let content = "GET url\n[Cookies]\nsid: {{";
        assert!(matches!(
            get_completion_context(content, pos(2, 8)),
            CompletionContext::VariableAfterDoubleBrace
        ));
    }

    #[test]
    fn pass4_var_single_in_url() {
        // Method check fires before variable check → MethodUrl
        let content = "GET {";
        assert!(matches!(
            get_completion_context(content, pos(0, 5)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass4_var_at_line_start_blocked() {
        // {{ at line start: variable check blocked, no method match → General
        let content = "{{host}}";
        assert!(matches!(
            get_completion_context(content, pos(0, 8)),
            CompletionContext::General
        ));
    }

    #[test]
    fn pass4_var_at_line_start_after_request() {
        // {{ at line start: suppressed, falls to General (no completions)
        let content = "POST url\n{{";
        assert!(matches!(
            get_completion_context(content, pos(1, 2)),
            CompletionContext::General
        ));
    }

    // -- Context Transition Tests --

    #[test]
    fn pass4_post_header_body_sequence() {
        // POST → header → empty → body start: correct transitions
        let content_header = "POST url\nContent-Type: json";
        assert!(matches!(
            get_completion_context(content_header, pos(1, 19)),
            CompletionContext::ContentTypeValue
        ));
        let content_empty = "POST url\nContent-Type: json\n";
        assert!(matches!(
            get_completion_context(content_empty, pos(2, 0)),
            CompletionContext::AfterRequest
        ));
        let content_body = "POST url\nContent-Type: json\n{";
        assert!(matches!(
            get_completion_context(content_body, pos(2, 1)),
            CompletionContext::JsonBodyStart
        ));
    }

    #[test]
    fn pass4_response_to_section() {
        // HTTP 200 → [Asserts]: correct transition
        let content_resp = "GET url\nHTTP 200\n[Asserts]\n";
        assert!(matches!(
            get_completion_context(content_resp, pos(3, 0)),
            CompletionContext::InAsserts
        ));
    }

    #[test]
    fn pass4_captures_to_new_entry() {
        // [Captures] + content + blank: LineStart
        let content = "GET url\nHTTP 200\n[Captures]\ntoken: jsonpath \"$.token\"\n\n";
        assert!(matches!(
            get_completion_context(content, pos(4, 0)),
            CompletionContext::LineStart
        ));
    }

    #[test]
    fn pass4_options_to_asserts() {
        let content = "GET url\nHTTP 200\n[Options]\nretry: 3\n[Asserts]\n";
        assert!(matches!(
            get_completion_context(content, pos(5, 0)),
            CompletionContext::InAsserts
        ));
    }

    #[test]
    fn pass4_multiple_headers() {
        // Two headers in sequence: both appropriate value contexts
        let content1 = "GET url\nContent-Type: json";
        assert!(matches!(
            get_completion_context(content1, pos(1, 13)),
            CompletionContext::ContentTypeValue
        ));
        let content2 = "GET url\nContent-Type: json\nAccept: ";
        assert!(matches!(
            get_completion_context(content2, pos(2, 8)),
            CompletionContext::ContentTypeValue
        ));
    }

    #[test]
    fn pass4_three_entry_transitions() {
        // Three full request/response blocks: correct LineStart between
        let content = "GET a\nHTTP 200\n\nPOST b\nHTTP 201\n\nDELETE c\nHTTP 204\n\n";
        assert!(matches!(
            get_completion_context(content, pos(2, 0)),
            CompletionContext::LineStart
        ));
        assert!(matches!(
            get_completion_context(content, pos(5, 0)),
            CompletionContext::LineStart
        ));
        assert!(matches!(
            get_completion_context(content, pos(8, 0)),
            CompletionContext::LineStart
        ));
    }

    // -- Assert/Query Tests --

    #[test]
    fn pass4_assert_count_filter() {
        let content = "GET url\nHTTP 200\n[Asserts]\njsonpath \"$.data\" count ";
        assert!(matches!(
            get_completion_context(content, pos(3, 25)),
            CompletionContext::AfterQuery
        ));
    }

    #[test]
    fn pass4_assert_iscollection() {
        let content = "GET url\nHTTP 200\n[Asserts]\njsonpath \"$.data\" isCollection";
        assert!(matches!(
            get_completion_context(content, pos(3, 30)),
            CompletionContext::AfterQuery
        ));
    }

    #[test]
    fn pass4_assert_isinteger() {
        let content = "GET url\nHTTP 200\n[Asserts]\njsonpath \"$.total\" isInteger";
        assert!(matches!(
            get_completion_context(content, pos(3, 28)),
            CompletionContext::AfterQuery
        ));
    }

    // ========================================================================
    // 3C. Pass 1 — Petstore API: Full CRUD Workflow
    // ========================================================================

    // -- Context Tests --

    #[test]
    fn pass1_empty_file() {
        assert!(matches!(
            get_completion_context("", pos(0, 0)),
            CompletionContext::LineStart
        ));
    }

    #[test]
    fn pass1_comment_line() {
        assert!(matches!(
            get_completion_context("# Petstore CRUD", pos(0, 15)),
            CompletionContext::General
        ));
    }

    #[test]
    fn pass1_after_comment() {
        assert!(matches!(
            get_completion_context("# Petstore\n", pos(1, 0)),
            CompletionContext::LineStart
        ));
    }

    #[test]
    fn pass1_typing_p() {
        let content = "# Petstore\nP";
        assert!(matches!(
            get_completion_context(content, pos(1, 1)),
            CompletionContext::LineStart
        ));
    }

    #[test]
    fn pass1_typing_po() {
        let content = "# Petstore\nPO";
        assert!(matches!(
            get_completion_context(content, pos(1, 2)),
            CompletionContext::LineStart
        ));
    }

    #[test]
    fn pass1_typing_pos() {
        let content = "# Petstore\nPOS";
        assert!(matches!(
            get_completion_context(content, pos(1, 3)),
            CompletionContext::LineStart
        ));
    }

    #[test]
    fn pass1_typing_post() {
        let content = "# Petstore\nPOST";
        assert!(matches!(
            get_completion_context(content, pos(1, 4)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass1_post_space() {
        let content = "# Petstore\nPOST ";
        assert!(matches!(
            get_completion_context(content, pos(1, 5)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass1_post_single_brace() {
        // Method check fires before variable check → MethodUrl
        let content = "# Petstore\nPOST {";
        assert!(matches!(
            get_completion_context(content, pos(1, 6)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass1_post_double_brace() {
        // Method check fires before variable check → MethodUrl
        let content = "# Petstore\nPOST {{";
        assert!(matches!(
            get_completion_context(content, pos(1, 7)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass1_post_host_var() {
        let content = "# Petstore\nPOST {{host}}/v2";
        assert!(matches!(
            get_completion_context(content, pos(1, 19)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass1_post_host_slash() {
        let content = "# Petstore\nPOST {{host}}/";
        assert!(matches!(
            get_completion_context(content, pos(1, 15)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass1_post_full_url() {
        let content = "# Petstore\nPOST {{host}}/v2/pet";
        assert!(matches!(
            get_completion_context(content, pos(1, 21)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass1_after_request_line() {
        let content = "# Petstore\nPOST {{host}}/v2/pet\n";
        assert!(matches!(
            get_completion_context(content, pos(2, 0)),
            CompletionContext::AfterRequest
        ));
    }

    #[test]
    fn pass1_typing_content_type() {
        let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type";
        assert!(matches!(
            get_completion_context(content, pos(2, 12)),
            CompletionContext::InHeaders
        ));
    }

    #[test]
    fn pass1_content_type_colon() {
        let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type: ";
        assert!(matches!(
            get_completion_context(content, pos(2, 15)),
            CompletionContext::ContentTypeValue
        ));
    }

    #[test]
    fn pass1_content_type_value() {
        let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type: application/json";
        assert!(matches!(
            get_completion_context(content, pos(2, 30)),
            CompletionContext::ContentTypeValue
        ));
    }

    #[test]
    fn pass1_after_header() {
        let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type: application/json\n";
        assert!(matches!(
            get_completion_context(content, pos(3, 0)),
            CompletionContext::AfterRequest
        ));
    }

    #[test]
    fn pass1_json_body_open() {
        let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type: application/json\n{";
        assert!(matches!(
            get_completion_context(content, pos(3, 1)),
            CompletionContext::JsonBodyStart
        ));
    }

    #[test]
    fn pass1_json_body_newline() {
        let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type: application/json\n{\n";
        assert!(matches!(
            get_completion_context(content, pos(4, 0)),
            CompletionContext::JsonBody
        ));
    }

    #[test]
    fn pass1_json_body_first_key() {
        let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type: application/json\n{\n  \"";
        assert!(matches!(
            get_completion_context(content, pos(4, 3)),
            CompletionContext::JsonBody
        ));
    }

    #[test]
    fn pass1_json_body_after_first() {
        let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type: application/json\n{\n  \"name\": \"doggie\",";
        assert!(matches!(
            get_completion_context(content, pos(4, 21)),
            CompletionContext::JsonBody
        ));
    }

    #[test]
    fn pass1_json_body_second_line() {
        let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type: application/json\n{\n  \"name\": \"doggie\",\n  ";
        assert!(matches!(
            get_completion_context(content, pos(5, 2)),
            CompletionContext::JsonBody
        ));
    }

    #[test]
    fn pass1_json_body_status() {
        let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type: application/json\n{\n  \"name\": \"doggie\",\n  \"photoUrls\": [],\n  \"status\": \"available\"";
        assert!(matches!(
            get_completion_context(content, pos(6, 24)),
            CompletionContext::JsonBody
        ));
    }

    #[test]
    fn pass1_json_body_close() {
        let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type: application/json\n{\n  \"name\": \"doggie\"\n}";
        assert!(matches!(
            get_completion_context(content, pos(5, 1)),
            CompletionContext::General
        ));
    }

    #[test]
    fn pass1_after_body() {
        let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type: application/json\n{\n  \"name\": \"doggie\"\n}\n";
        assert!(matches!(
            get_completion_context(content, pos(6, 0)),
            CompletionContext::General
        ));
    }

    #[test]
    fn pass1_http_version() {
        let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type: application/json\n{\n  \"name\": \"doggie\"\n}\nHTTP";
        assert!(matches!(
            get_completion_context(content, pos(6, 4)),
            CompletionContext::HttpVersion
        ));
    }

    #[test]
    fn pass1_http_status() {
        let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type: application/json\n{\n  \"name\": \"doggie\"\n}\nHTTP ";
        assert!(matches!(
            get_completion_context(content, pos(6, 5)),
            CompletionContext::HttpStatus
        ));
    }

    #[test]
    fn pass1_http_200() {
        let content = "# Petstore\nPOST {{host}}/v2/pet\nContent-Type: application/json\n{\n  \"name\": \"doggie\"\n}\nHTTP 200";
        assert!(matches!(
            get_completion_context(content, pos(6, 8)),
            CompletionContext::HttpStatus
        ));
    }

    #[test]
    fn pass1_after_response() {
        let content = "# Petstore\nPOST {{host}}/v2/pet\n{\n  \"name\": \"doggie\"\n}\nHTTP 200\n";
        assert!(matches!(
            get_completion_context(content, pos(6, 0)),
            CompletionContext::AfterResponse
        ));
    }

    #[test]
    fn pass1_section_bracket() {
        let content = "# Petstore\nPOST url\n{\n}\nHTTP 200\n[";
        assert!(matches!(
            get_completion_context(content, pos(5, 1)),
            CompletionContext::Section
        ));
    }

    #[test]
    fn pass1_captures_section() {
        let content = "# Petstore\nPOST url\n{\n}\nHTTP 200\n[Captures]\n";
        assert!(matches!(
            get_completion_context(content, pos(6, 0)),
            CompletionContext::InCaptures
        ));
    }

    #[test]
    fn pass1_capture_typing() {
        let content = "# Petstore\nPOST url\n{\n}\nHTTP 200\n[Captures]\npet_id: ";
        assert!(matches!(
            get_completion_context(content, pos(6, 8)),
            CompletionContext::InCaptures
        ));
    }

    #[test]
    fn pass1_capture_jsonpath() {
        let content = "# Petstore\nPOST url\n{\n}\nHTTP 200\n[Captures]\npet_id: jsonpath ";
        assert!(matches!(
            get_completion_context(content, pos(6, 17)),
            CompletionContext::InCaptures
        ));
    }

    #[test]
    fn pass1_between_entries() {
        let content =
            "# Petstore\nPOST url\n{\n}\nHTTP 200\n[Captures]\npet_id: jsonpath \"$.id\"\n\n";
        assert!(matches!(
            get_completion_context(content, pos(7, 0)),
            CompletionContext::LineStart
        ));
    }

    #[test]
    fn pass1_get_method() {
        let content = "POST url\nHTTP 200\n\nGET ";
        assert!(matches!(
            get_completion_context(content, pos(3, 4)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass1_get_var_in_url() {
        // Method check fires before variable check → MethodUrl
        let content = "POST url\nHTTP 200\n\nGET {{host}}/v2/pet/{{";
        assert!(matches!(
            get_completion_context(content, pos(3, 22)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass1_get_full_url() {
        let content = "POST url\nHTTP 200\n\nGET {{host}}/v2/pet/{{pet_id}}";
        assert!(matches!(
            get_completion_context(content, pos(3, 31)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass1_asserts_section() {
        let content = "POST url\nHTTP 200\n\nGET url\nHTTP 200\n[Asserts]\n";
        assert!(matches!(
            get_completion_context(content, pos(6, 0)),
            CompletionContext::InAsserts
        ));
    }

    #[test]
    fn pass1_assert_jsonpath() {
        // "jsonpath" without trailing space → InAsserts (is_after_query requires extra chars)
        let content = "POST url\nHTTP 200\n\nGET url\nHTTP 200\n[Asserts]\njsonpath";
        assert!(matches!(
            get_completion_context(content, pos(6, 8)),
            CompletionContext::InAsserts
        ));
    }

    #[test]
    fn pass1_assert_after_query() {
        let content = "POST url\nHTTP 200\n\nGET url\nHTTP 200\n[Asserts]\njsonpath \"$.name\" ";
        assert!(matches!(
            get_completion_context(content, pos(6, 18)),
            CompletionContext::AfterQuery
        ));
    }

    #[test]
    fn pass1_assert_predicate() {
        let content = "POST url\nHTTP 200\n\nGET url\nHTTP 200\n[Asserts]\njsonpath \"$.name\" == ";
        assert!(matches!(
            get_completion_context(content, pos(6, 21)),
            CompletionContext::AfterQuery
        ));
    }

    #[test]
    fn pass1_second_assert() {
        let content = "POST url\nHTTP 200\n\nGET url\nHTTP 200\n[Asserts]\njsonpath \"$.name\" == \"doggie\"\n";
        assert!(matches!(
            get_completion_context(content, pos(7, 0)),
            CompletionContext::InAsserts
        ));
    }

    #[test]
    fn pass1_put_method() {
        let content = "GET url\nHTTP 200\n\nPUT ";
        assert!(matches!(
            get_completion_context(content, pos(3, 4)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass1_put_body_start() {
        let content = "GET url\nHTTP 200\n\nPUT url\nContent-Type: json\n{";
        assert!(matches!(
            get_completion_context(content, pos(5, 1)),
            CompletionContext::JsonBodyStart
        ));
    }

    #[test]
    fn pass1_put_body_var() {
        let content = "GET url\nHTTP 200\n\nPUT url\n{\n  \"id\": {{";
        assert!(matches!(
            get_completion_context(content, pos(5, 10)),
            CompletionContext::VariableAfterDoubleBrace
        ));
    }

    #[test]
    fn pass1_delete_method() {
        let content = "GET url\nHTTP 200\n\nDELETE ";
        assert!(matches!(
            get_completion_context(content, pos(3, 7)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass1_delete_url() {
        let content = "GET url\nHTTP 200\n\nDELETE {{host}}/v2/pet/{{pet_id}}";
        assert!(matches!(
            get_completion_context(content, pos(3, 34)),
            CompletionContext::MethodUrl
        ));
    }

    // -- Schema Tests (Pass 1) --

    #[test]
    fn pass1_pet_snippet_required_first() {
        let s = petstore_pet_schema();
        let snippet = s.generate_snippet(None);
        let name_pos = snippet.find("\"name\"").unwrap();
        let photo_pos = snippet.find("\"photoUrls\"").unwrap();
        let category_pos = snippet.find("\"category\"").unwrap();
        let tags_pos = snippet.find("\"tags\"").unwrap();
        assert!(
            name_pos < category_pos,
            "required 'name' should come before optional 'category'"
        );
        assert!(
            photo_pos < tags_pos,
            "required 'photoUrls' should come before optional 'tags'"
        );
    }

    #[test]
    fn pass1_pet_enum_status() {
        let s = petstore_pet_schema();
        let snippet = s.generate_snippet(None);
        // enum uses first value via value_to_snippet
        assert!(
            snippet.contains("available"),
            "status enum should contain 'available'"
        );
    }

    #[test]
    fn pass1_pet_nested_category() {
        let s = petstore_pet_schema();
        let snippet = s.generate_snippet(None);
        assert!(
            snippet.contains("\"category\""),
            "snippet should contain category"
        );
        // category is an object, so it should have nested structure
        assert!(
            snippet.contains("\"category\": {"),
            "category should be nested object"
        );
    }

    #[test]
    fn pass1_pet_array_photourls() {
        let s = petstore_pet_schema();
        let snippet = s.generate_snippet(None);
        assert!(
            snippet.contains("\"photoUrls\": ["),
            "photoUrls should be array"
        );
    }

    #[test]
    fn pass1_defined_keys_filter() {
        let lines = vec!["{", "  \"name\": \"doggie\",", "  \"photoUrls\": [],", ""];
        let keys = find_defined_json_keys(&lines, 3);
        assert!(keys.contains(&"name".to_string()));
        assert!(keys.contains(&"photoUrls".to_string()));
    }

    #[test]
    fn pass1_url_matches_pet() {
        assert!(url_matches_pattern("{{host}}/v2/pet", "**/pet"));
    }

    #[test]
    fn pass1_url_no_match_order() {
        assert!(!url_matches_pattern("{{host}}/v2/pet", "**/store/order"));
    }

    // ========================================================================
    // 3D. Pass 2 — Train Travel API: Payment with Enums
    // ========================================================================

    // -- Context Tests --

    #[test]
    fn pass2_comment() {
        assert!(matches!(
            get_completion_context("# Book train\n", pos(1, 0)),
            CompletionContext::LineStart
        ));
    }

    #[test]
    fn pass2_post_space() {
        assert!(matches!(
            get_completion_context("POST ", pos(0, 5)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass2_url_single_brace() {
        // Method check fires before variable check → MethodUrl
        assert!(matches!(
            get_completion_context("POST {", pos(0, 6)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass2_url_double_brace() {
        // Method check fires before variable check → MethodUrl
        assert!(matches!(
            get_completion_context("POST {{", pos(0, 7)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass2_url_complete() {
        assert!(matches!(
            get_completion_context("POST {{api_base}}/bookings", pos(0, 26)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass2_after_post() {
        let content = "POST {{api_base}}/bookings\n";
        assert!(matches!(
            get_completion_context(content, pos(1, 0)),
            CompletionContext::AfterRequest
        ));
    }

    #[test]
    fn pass2_auth_typing() {
        let content = "POST {{api_base}}/bookings\nAuthorization";
        assert!(matches!(
            get_completion_context(content, pos(1, 13)),
            CompletionContext::InHeaders
        ));
    }

    #[test]
    fn pass2_auth_colon() {
        let content = "POST {{api_base}}/bookings\nAuthorization: ";
        assert!(matches!(
            get_completion_context(content, pos(1, 15)),
            CompletionContext::AuthorizationValue
        ));
    }

    #[test]
    fn pass2_auth_bearer_text() {
        let content = "POST {{api_base}}/bookings\nAuthorization: Bearer ";
        assert!(matches!(
            get_completion_context(content, pos(1, 22)),
            CompletionContext::AuthorizationValue
        ));
    }

    #[test]
    fn pass2_auth_var() {
        let content = "POST {{api_base}}/bookings\nAuthorization: Bearer {{";
        assert!(matches!(
            get_completion_context(content, pos(1, 24)),
            CompletionContext::VariableAfterDoubleBrace
        ));
    }

    #[test]
    fn pass2_after_auth_header() {
        let content = "POST {{api_base}}/bookings\nAuthorization: Bearer {{token}}\nContent-Type: application/json\n";
        assert!(matches!(
            get_completion_context(content, pos(3, 0)),
            CompletionContext::AfterRequest
        ));
    }

    #[test]
    fn pass2_body_open() {
        let content = "POST {{api_base}}/bookings\nContent-Type: application/json\n{";
        assert!(matches!(
            get_completion_context(content, pos(2, 1)),
            CompletionContext::JsonBodyStart
        ));
    }

    #[test]
    fn pass2_inside_body() {
        let content = "POST {{api_base}}/bookings\nContent-Type: application/json\n{\n";
        assert!(matches!(
            get_completion_context(content, pos(3, 0)),
            CompletionContext::JsonBody
        ));
    }

    #[test]
    fn pass2_trip_id_var() {
        let content =
            "POST {{api_base}}/bookings\nContent-Type: application/json\n{\n  \"trip_id\": \"{{";
        assert!(matches!(
            get_completion_context(content, pos(3, 17)),
            CompletionContext::VariableAfterDoubleBrace
        ));
    }

    #[test]
    fn pass2_body_boolean() {
        let content =
            "POST {{api_base}}/bookings\n{\n  \"trip_id\": \"abc\",\n  \"has_bicycle\": true,";
        assert!(matches!(
            get_completion_context(content, pos(3, 24)),
            CompletionContext::JsonBody
        ));
    }

    #[test]
    fn pass2_body_close() {
        let content = "POST {{api_base}}/bookings\n{\n  \"trip_id\": \"abc\"\n}";
        assert!(matches!(
            get_completion_context(content, pos(3, 1)),
            CompletionContext::General
        ));
    }

    #[test]
    fn pass2_http_201() {
        let content = "POST url\n{\n}\nHTTP 201";
        assert!(matches!(
            get_completion_context(content, pos(3, 8)),
            CompletionContext::HttpStatus
        ));
    }

    #[test]
    fn pass2_captures() {
        let content = "POST url\n{\n}\nHTTP 201\n[Captures]\n";
        assert!(matches!(
            get_completion_context(content, pos(5, 0)),
            CompletionContext::InCaptures
        ));
    }

    #[test]
    fn pass2_capture_booking() {
        let content = "POST url\n{\n}\nHTTP 201\n[Captures]\nbooking_id: jsonpath ";
        assert!(matches!(
            get_completion_context(content, pos(5, 21)),
            CompletionContext::InCaptures
        ));
    }

    #[test]
    fn pass2_between_entries() {
        let content = "POST url\n{\n}\nHTTP 201\n[Captures]\nbooking_id: jsonpath \"$.id\"\n\n";
        assert!(matches!(
            get_completion_context(content, pos(6, 0)),
            CompletionContext::LineStart
        ));
    }

    #[test]
    fn pass2_payment_post() {
        let content = "POST url\nHTTP 201\n\nPOST ";
        assert!(matches!(
            get_completion_context(content, pos(3, 5)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass2_payment_url_var() {
        // Method check fires before variable check → MethodUrl
        let content = "POST url\nHTTP 201\n\nPOST {{api_base}}/bookings/{{";
        assert!(matches!(
            get_completion_context(content, pos(3, 31)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass2_payment_full_url() {
        let content = "POST url\nHTTP 201\n\nPOST {{api_base}}/bookings/{{booking_id}}/payment";
        assert!(matches!(
            get_completion_context(content, pos(3, 51)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass2_payment_auth_var() {
        let content = "POST url\nHTTP 201\n\nPOST {{api_base}}/bookings/{{booking_id}}/payment\nAuthorization: Bearer {{";
        assert!(matches!(
            get_completion_context(content, pos(4, 24)),
            CompletionContext::VariableAfterDoubleBrace
        ));
    }

    #[test]
    fn pass2_payment_body_start() {
        let content = "POST url\nHTTP 201\n\nPOST payment_url\nContent-Type: json\n{";
        assert!(matches!(
            get_completion_context(content, pos(5, 1)),
            CompletionContext::JsonBodyStart
        ));
    }

    #[test]
    fn pass2_payment_inside() {
        let content = "POST url\nHTTP 201\n\nPOST payment_url\n{\n";
        assert!(matches!(
            get_completion_context(content, pos(5, 0)),
            CompletionContext::JsonBody
        ));
    }

    #[test]
    fn pass2_payment_amount() {
        let content = "POST url\nHTTP 201\n\nPOST payment_url\n{\n  \"amount\": 49.99,";
        assert!(matches!(
            get_completion_context(content, pos(5, 18)),
            CompletionContext::JsonBody
        ));
    }

    #[test]
    fn pass2_payment_close() {
        let content = "POST url\nHTTP 201\n\nPOST payment_url\n{\n  \"amount\": 49.99\n}";
        assert!(matches!(
            get_completion_context(content, pos(6, 1)),
            CompletionContext::General
        ));
    }

    #[test]
    fn pass2_payment_response() {
        let content = "POST url\nHTTP 201\n\nPOST payment_url\n{\n}\nHTTP";
        assert!(matches!(
            get_completion_context(content, pos(6, 4)),
            CompletionContext::HttpVersion
        ));
    }

    #[test]
    fn pass2_payment_status() {
        let content = "POST url\nHTTP 201\n\nPOST payment_url\n{\n}\nHTTP 200";
        assert!(matches!(
            get_completion_context(content, pos(6, 8)),
            CompletionContext::HttpStatus
        ));
    }

    #[test]
    fn pass2_payment_asserts() {
        let content = "POST url\nHTTP 201\n\nPOST payment_url\n{\n}\nHTTP 200\n[Asserts]\n";
        assert!(matches!(
            get_completion_context(content, pos(8, 0)),
            CompletionContext::InAsserts
        ));
    }

    #[test]
    fn pass2_assert_jsonpath_status() {
        let content = "POST url\nHTTP 201\n\nPOST payment_url\n{\n}\nHTTP 200\n[Asserts]\njsonpath \"$.status\" ";
        assert!(matches!(
            get_completion_context(content, pos(8, 20)),
            CompletionContext::AfterQuery
        ));
    }

    // -- Schema & Helper Tests (Pass 2) --

    #[test]
    fn pass2_booking_required_first() {
        let s = train_booking_schema();
        let snippet = s.generate_snippet(None);
        let trip_pos = snippet.find("\"trip_id\"").unwrap();
        let passenger_pos = snippet.find("\"passenger_name\"").unwrap();
        let bicycle_pos = snippet.find("\"has_bicycle\"").unwrap();
        let dog_pos = snippet.find("\"has_dog\"").unwrap();
        assert!(
            trip_pos < bicycle_pos,
            "required trip_id before optional has_bicycle"
        );
        assert!(
            passenger_pos < dog_pos,
            "required passenger_name before optional has_dog"
        );
    }

    #[test]
    fn pass2_booking_uuid_format() {
        let s = train_booking_schema();
        let mut defaults = serde_json::Map::new();
        defaults.insert(
            "string:uuid".to_string(),
            serde_json::json!("00000000-0000-0000-0000-000000000000"),
        );
        let snippet = s.generate_snippet(Some(&defaults));
        assert!(
            snippet.contains("00000000-0000-0000-0000-000000000000"),
            "uuid format should use zero UUID from defaults"
        );
    }

    #[test]
    fn pass2_booking_boolean_default() {
        let s = train_booking_schema();
        let snippet = s.generate_snippet(None);
        // has_bicycle has default=false, so snippet should contain false
        assert!(
            snippet.contains("false"),
            "has_bicycle default should be false"
        );
    }

    #[test]
    fn pass2_booking_has_dog_default() {
        let s = train_booking_schema();
        let snippet = s.generate_snippet(None);
        // Both has_bicycle and has_dog have default=false
        let first_false = snippet.find("false").unwrap();
        let second_false = snippet[first_false + 5..].find("false");
        assert!(
            second_false.is_some(),
            "should have two false values for two boolean defaults"
        );
    }

    #[test]
    fn pass2_payment_enum_currency() {
        let s = train_payment_schema();
        let snippet = s.generate_snippet(None);
        // enum uses first value
        assert!(
            snippet.contains("USD"),
            "currency enum should contain USD (first value)"
        );
    }

    #[test]
    fn pass2_payment_enum_source() {
        let s = train_payment_schema();
        let snippet = s.generate_snippet(None);
        // enum uses first value
        assert!(
            snippet.contains("card"),
            "source enum should contain 'card' (first value)"
        );
    }

    #[test]
    fn pass2_payment_min_year() {
        let s = train_payment_schema();
        let snippet = s.generate_snippet(None);
        assert!(snippet.contains("2024"), "exp_year minimum should use 2024");
    }

    #[test]
    fn pass2_payment_min_month() {
        let s = train_payment_schema();
        let snippet = s.generate_snippet(None);
        // exp_month has minimum=1
        // In the snippet output: ${N:1} for minimum 1
        assert!(snippet.contains(":1}"), "exp_month minimum should use 1");
    }

    #[test]
    fn pass2_payment_number_type() {
        let s = train_payment_schema();
        let snippet = s.generate_snippet(None);
        // amount type=number → uses 0 as default
        assert!(
            snippet.contains(":0}"),
            "amount should use 0 as default for number type"
        );
    }

    #[test]
    fn pass2_url_matches_booking() {
        assert!(url_matches_pattern("{{api_base}}/bookings", "**/bookings"));
    }

    #[test]
    fn pass2_url_matches_payment() {
        assert!(url_matches_pattern(
            "{{api_base}}/bookings/{{id}}/payment",
            "**/bookings/*/payment"
        ));
    }

    #[test]
    fn pass2_url_no_match_wrong() {
        assert!(!url_matches_pattern("{{api_base}}/trips", "**/bookings"));
    }

    #[test]
    fn pass2_find_url_booking() {
        let lines = vec!["POST {{api_base}}/bookings", "Content-Type: json", "{", ""];
        assert_eq!(
            find_current_entry_url(&lines, 3),
            Some("{{api_base}}/bookings".to_string())
        );
    }

    #[test]
    fn pass2_find_url_payment() {
        let lines = vec![
            "POST {{api_base}}/bookings",
            "HTTP 201",
            "",
            "POST {{api_base}}/bookings/{{booking_id}}/payment",
            "{",
            "",
        ];
        assert_eq!(
            find_current_entry_url(&lines, 5),
            Some("{{api_base}}/bookings/{{booking_id}}/payment".to_string())
        );
    }

    #[test]
    fn pass2_defined_keys_payment() {
        let lines = vec!["{", "  \"amount\": 49.99,", "  \"currency\": \"USD\",", ""];
        let keys = find_defined_json_keys(&lines, 3);
        assert!(keys.contains(&"amount".to_string()));
        assert!(keys.contains(&"currency".to_string()));
    }

    #[test]
    fn pass2_body_started_payment() {
        let lines = vec!["POST payment_url", "{", "  \"amount\": 49.99", ""];
        assert_eq!(has_body_started(&lines, 3), (true, Some("json")));
    }

    #[test]
    fn pass2_json_body_detection() {
        let lines = vec!["POST payment_url", "{", "  \"amount\": 49.99", ""];
        assert!(is_in_json_body(&lines, 3));
    }

    #[test]
    fn pass2_json_body_after_close() {
        let lines = vec!["POST payment_url", "{", "  \"amount\": 49.99", "}", ""];
        assert!(!is_in_json_body(&lines, 4));
    }

    // ========================================================================
    // 3E. Pass 3 — Museum API: allOf Composition + Assertions
    // ========================================================================

    // -- Context Tests --

    #[test]
    fn pass3_post_events() {
        let content = "POST {{museum_api}}/special-events";
        assert!(matches!(
            get_completion_context(content, pos(0, 34)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass3_after_post() {
        let content = "POST {{museum_api}}/special-events\n";
        assert!(matches!(
            get_completion_context(content, pos(1, 0)),
            CompletionContext::AfterRequest
        ));
    }

    #[test]
    fn pass3_auth_value() {
        let content = "POST {{museum_api}}/special-events\nAuthorization: ";
        assert!(matches!(
            get_completion_context(content, pos(1, 15)),
            CompletionContext::AuthorizationValue
        ));
    }

    #[test]
    fn pass3_body_start() {
        let content = "POST {{museum_api}}/special-events\nContent-Type: json\n{";
        assert!(matches!(
            get_completion_context(content, pos(2, 1)),
            CompletionContext::JsonBodyStart
        ));
    }

    #[test]
    fn pass3_body_name() {
        let content =
            "POST {{museum_api}}/special-events\n{\n  \"name\": \"Impressionist Masters\",";
        assert!(matches!(
            get_completion_context(content, pos(2, 35)),
            CompletionContext::JsonBody
        ));
    }

    #[test]
    fn pass3_body_location() {
        let content = "POST {{museum_api}}/special-events\n{\n  \"name\": \"x\",\n  \"location\": \"West Wing\",";
        assert!(matches!(
            get_completion_context(content, pos(3, 25)),
            CompletionContext::JsonBody
        ));
    }

    #[test]
    fn pass3_body_eventtype() {
        let content = "POST {{museum_api}}/special-events\n{\n  \"name\": \"x\",\n  \"location\": \"y\",\n  \"eventType\": \"event\",";
        assert!(matches!(
            get_completion_context(content, pos(4, 22)),
            CompletionContext::JsonBody
        ));
    }

    #[test]
    fn pass3_body_price() {
        let content = "POST {{museum_api}}/special-events\n{\n  \"name\": \"x\",\n  \"location\": \"y\",\n  \"eventType\": \"event\",\n  \"price\": 25.00";
        assert!(matches!(
            get_completion_context(content, pos(5, 14)),
            CompletionContext::JsonBody
        ));
    }

    #[test]
    fn pass3_body_close() {
        let content = "POST {{museum_api}}/special-events\n{\n  \"name\": \"x\"\n}";
        assert!(matches!(
            get_completion_context(content, pos(3, 1)),
            CompletionContext::General
        ));
    }

    #[test]
    fn pass3_http_201() {
        let content = "POST url\n{\n}\nHTTP 201";
        assert!(matches!(
            get_completion_context(content, pos(3, 8)),
            CompletionContext::HttpStatus
        ));
    }

    #[test]
    fn pass3_captures() {
        let content = "POST url\n{\n}\nHTTP 201\n[Captures]\n";
        assert!(matches!(
            get_completion_context(content, pos(5, 0)),
            CompletionContext::InCaptures
        ));
    }

    #[test]
    fn pass3_capture_event_id() {
        let content = "POST url\n{\n}\nHTTP 201\n[Captures]\nevent_id: jsonpath";
        assert!(matches!(
            get_completion_context(content, pos(5, 18)),
            CompletionContext::InCaptures
        ));
    }

    #[test]
    fn pass3_asserts_section() {
        let content = "POST url\nHTTP 200\n[Asserts]\n";
        assert!(matches!(
            get_completion_context(content, pos(3, 0)),
            CompletionContext::InAsserts
        ));
    }

    #[test]
    fn pass3_assert_status_query() {
        // "status" without trailing space → InAsserts (is_after_query requires len > keyword.len())
        let content = "POST url\nHTTP 200\n[Asserts]\nstatus";
        assert!(matches!(
            get_completion_context(content, pos(3, 6)),
            CompletionContext::InAsserts
        ));
    }

    #[test]
    fn pass3_assert_status_predicate() {
        let content = "POST url\nHTTP 200\n[Asserts]\nstatus == ";
        assert!(matches!(
            get_completion_context(content, pos(3, 10)),
            CompletionContext::AfterQuery
        ));
    }

    #[test]
    fn pass3_assert_jsonpath_name() {
        let content = "POST url\nHTTP 200\n[Asserts]\njsonpath \"$.name\" ";
        assert!(matches!(
            get_completion_context(content, pos(3, 18)),
            CompletionContext::AfterQuery
        ));
    }

    #[test]
    fn pass3_assert_isnumber() {
        let content = "POST url\nHTTP 200\n[Asserts]\njsonpath \"$.price\" isNumber";
        assert!(matches!(
            get_completion_context(content, pos(3, 27)),
            CompletionContext::AfterQuery
        ));
    }

    #[test]
    fn pass3_assert_header_query() {
        let content = "POST url\nHTTP 200\n[Asserts]\nheader \"Content-Type\" ";
        assert!(matches!(
            get_completion_context(content, pos(3, 23)),
            CompletionContext::AfterQuery
        ));
    }

    #[test]
    fn pass3_assert_contains() {
        let content = "POST url\nHTTP 200\n[Asserts]\nheader \"Content-Type\" contains ";
        assert!(matches!(
            get_completion_context(content, pos(3, 32)),
            CompletionContext::AfterQuery
        ));
    }

    #[test]
    fn pass3_assert_duration() {
        // "duration" without trailing space → InAsserts
        let content = "POST url\nHTTP 200\n[Asserts]\nduration";
        assert!(matches!(
            get_completion_context(content, pos(3, 8)),
            CompletionContext::InAsserts
        ));
    }

    #[test]
    fn pass3_assert_duration_pred() {
        let content = "POST url\nHTTP 200\n[Asserts]\nduration < ";
        assert!(matches!(
            get_completion_context(content, pos(3, 11)),
            CompletionContext::AfterQuery
        ));
    }

    #[test]
    fn pass3_between_entries_2() {
        let content = "POST url\nHTTP 200\n[Asserts]\nstatus == 200\n\n";
        assert!(matches!(
            get_completion_context(content, pos(4, 0)),
            CompletionContext::LineStart
        ));
    }

    #[test]
    fn pass3_ticket_post() {
        let content = "POST url\nHTTP 201\n\nPOST {{museum_api}}/tickets";
        assert!(matches!(
            get_completion_context(content, pos(3, 29)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass3_ticket_body_start() {
        let content = "POST url\nHTTP 201\n\nPOST {{museum_api}}/tickets\nContent-Type: json\n{";
        assert!(matches!(
            get_completion_context(content, pos(5, 1)),
            CompletionContext::JsonBodyStart
        ));
    }

    #[test]
    fn pass3_ticket_inside() {
        let content = "POST url\nHTTP 201\n\nPOST {{museum_api}}/tickets\n{\n";
        assert!(matches!(
            get_completion_context(content, pos(5, 0)),
            CompletionContext::JsonBody
        ));
    }

    #[test]
    fn pass3_ticket_var_in_value() {
        let content = "POST url\nHTTP 201\n\nPOST {{museum_api}}/tickets\n{\n  \"eventId\": \"{{";
        assert!(matches!(
            get_completion_context(content, pos(5, 16)),
            CompletionContext::VariableAfterDoubleBrace
        ));
    }

    #[test]
    fn pass3_ticket_asserts() {
        let content = "POST url\nHTTP 201\n\nPOST ticket_url\n{\n}\nHTTP 200\n[Asserts]\n";
        assert!(matches!(
            get_completion_context(content, pos(8, 0)),
            CompletionContext::InAsserts
        ));
    }

    #[test]
    fn pass3_assert_exists() {
        let content = "POST url\nHTTP 200\n[Asserts]\njsonpath \"$.ticketId\" exists";
        assert!(matches!(
            get_completion_context(content, pos(3, 28)),
            CompletionContext::AfterQuery
        ));
    }

    #[test]
    fn pass3_assert_isstring() {
        let content = "POST url\nHTTP 200\n[Asserts]\njsonpath \"$.ticketId\" isString";
        assert!(matches!(
            get_completion_context(content, pos(3, 30)),
            CompletionContext::AfterQuery
        ));
    }

    #[test]
    fn pass3_get_method() {
        let content = "POST url\nHTTP 201\n\nGET ";
        assert!(matches!(
            get_completion_context(content, pos(3, 4)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass3_get_var_url() {
        // Method check fires before variable check → MethodUrl
        let content = "POST url\nHTTP 201\n\nGET {{museum_api}}/special-events/{{";
        assert!(matches!(
            get_completion_context(content, pos(3, 38)),
            CompletionContext::MethodUrl
        ));
    }

    #[test]
    fn pass3_get_response() {
        let content = "POST url\nHTTP 201\n\nGET url\nHTTP 200";
        assert!(matches!(
            get_completion_context(content, pos(4, 8)),
            CompletionContext::HttpStatus
        ));
    }

    #[test]
    fn pass3_options_section() {
        let content = "GET url\n[Options]\n";
        assert!(matches!(
            get_completion_context(content, pos(2, 0)),
            CompletionContext::InOptions
        ));
    }

    #[test]
    fn pass3_option_retry() {
        let content = "GET url\n[Options]\nretry: ";
        assert!(matches!(
            get_completion_context(content, pos(2, 7)),
            CompletionContext::InOptions
        ));
    }

    #[test]
    fn pass3_option_interval() {
        let content = "GET url\n[Options]\nretry-interval: ";
        assert!(matches!(
            get_completion_context(content, pos(2, 16)),
            CompletionContext::InOptions
        ));
    }

    #[test]
    fn pass3_asserts_after_options() {
        let content = "GET url\nHTTP 200\n[Options]\nretry: 3\n[Asserts]\n";
        assert!(matches!(
            get_completion_context(content, pos(5, 0)),
            CompletionContext::InAsserts
        ));
    }

    #[test]
    fn pass3_final_assert() {
        let content = "GET url\nHTTP 200\n[Asserts]\njsonpath \"$.name\" ";
        assert!(matches!(
            get_completion_context(content, pos(3, 18)),
            CompletionContext::AfterQuery
        ));
    }

    // -- Schema Tests (Pass 3) --

    #[test]
    fn pass3_event_required_order() {
        let s = museum_event_schema();
        let snippet = s.generate_snippet(None);
        let name_pos = snippet.find("\"name\"").unwrap();
        let location_pos = snippet.find("\"location\"").unwrap();
        let event_type_pos = snippet.find("\"eventType\"").unwrap();
        let price_pos = snippet.find("\"price\"").unwrap();
        // Optional fields
        let dates_pos = snippet.find("\"dates\"").unwrap();
        let desc_pos = snippet.find("\"description\"").unwrap();
        assert!(name_pos < dates_pos, "required name before optional dates");
        assert!(
            location_pos < desc_pos,
            "required location before optional description"
        );
        assert!(
            event_type_pos < dates_pos,
            "required eventType before optional dates"
        );
        assert!(
            price_pos < desc_pos,
            "required price before optional description"
        );
    }

    #[test]
    fn pass3_event_enum_type() {
        let s = museum_event_schema();
        let snippet = s.generate_snippet(None);
        // enum uses first value
        assert!(
            snippet.contains("event"),
            "eventType enum should contain 'event'"
        );
    }

    #[test]
    fn pass3_event_example_name() {
        let s = museum_event_schema();
        let snippet = s.generate_snippet(None);
        assert!(
            snippet.contains("Mona Lisa Exclusive Viewing"),
            "name example should be in snippet"
        );
    }

    #[test]
    fn pass3_event_example_location() {
        let s = museum_event_schema();
        let snippet = s.generate_snippet(None);
        assert!(
            snippet.contains("West Wing Gallery"),
            "location example should be in snippet"
        );
    }

    #[test]
    fn pass3_event_example_price() {
        let s = museum_event_schema();
        let snippet = s.generate_snippet(None);
        assert!(
            snippet.contains("25"),
            "price example (25.0) should be in snippet"
        );
    }

    #[test]
    fn pass3_event_nested_dates() {
        let s = museum_event_schema();
        let snippet = s.generate_snippet(None);
        assert!(snippet.contains("\"dates\": ["), "dates should be array");
        assert!(
            snippet.contains("\"startDate\""),
            "dates items should have startDate"
        );
        assert!(
            snippet.contains("\"endDate\""),
            "dates items should have endDate"
        );
    }

    #[test]
    fn pass3_ticket_enum_type() {
        let s = museum_ticket_schema();
        let snippet = s.generate_snippet(None);
        // enum uses first value
        assert!(
            snippet.contains("general"),
            "ticketType enum should contain 'general'"
        );
    }

    #[test]
    fn pass3_ticket_date_format() {
        let s = museum_ticket_schema();
        let mut defaults = serde_json::Map::new();
        defaults.insert("string:date".to_string(), serde_json::json!("2024-01-01"));
        let snippet = s.generate_snippet(Some(&defaults));
        assert!(
            snippet.contains("2024-01-01"),
            "ticketDate date format should use 2024-01-01 from defaults"
        );
    }

    #[test]
    fn pass3_ticket_email_format() {
        let s = museum_ticket_schema();
        let mut defaults = serde_json::Map::new();
        defaults.insert(
            "string:email".to_string(),
            serde_json::json!("user@example.com"),
        );
        let snippet = s.generate_snippet(Some(&defaults));
        assert!(
            snippet.contains("user@example.com"),
            "email format should use user@example.com from defaults"
        );
    }

    #[test]
    fn pass3_ticket_uuid_format() {
        let s = museum_ticket_schema();
        let mut defaults = serde_json::Map::new();
        defaults.insert(
            "string:uuid".to_string(),
            serde_json::json!("00000000-0000-0000-0000-000000000000"),
        );
        let snippet = s.generate_snippet(Some(&defaults));
        assert!(
            snippet.contains("00000000-0000-0000-0000-000000000000"),
            "uuid format should use zero UUID from defaults"
        );
    }

    #[test]
    fn pass3_url_matches_events() {
        assert!(url_matches_pattern(
            "{{museum_api}}/special-events",
            "**/special-events"
        ));
    }

    #[test]
    fn pass3_url_matches_tickets() {
        assert!(url_matches_pattern("{{museum_api}}/tickets", "**/tickets"));
    }

    #[test]
    fn pass3_keys_event_body() {
        let lines = vec![
            "{",
            "  \"name\": \"x\",",
            "  \"location\": \"y\",",
            "  \"eventType\": \"event\",",
            "  \"price\": 25.00,",
            "",
        ];
        let keys = find_defined_json_keys(&lines, 5);
        assert!(keys.contains(&"name".to_string()));
        assert!(keys.contains(&"location".to_string()));
        assert!(keys.contains(&"eventType".to_string()));
        assert!(keys.contains(&"price".to_string()));
        assert_eq!(keys.len(), 4);
    }

    // ========================================================================
    // Phase 4: get_json_property_key_at_position tests
    // ========================================================================

    #[test]
    fn prop_key_cursor_on_key_name() {
        let line = r#"  "email": "user@example.com","#;
        let result = get_json_property_key_at_position(line, 5);
        assert!(result.is_some());
        let (name, start, end) = result.unwrap();
        assert_eq!(name, "email");
        assert_eq!(start, 2); // opening quote
        assert_eq!(end, 9); // after closing quote
    }

    #[test]
    fn prop_key_cursor_on_opening_quote() {
        let line = r#"  "name": "value","#;
        let result = get_json_property_key_at_position(line, 2);
        assert!(result.is_some());
        assert_eq!(result.unwrap().0, "name");
    }

    #[test]
    fn prop_key_cursor_on_closing_quote() {
        let line = r#"  "name": "value","#;
        let result = get_json_property_key_at_position(line, 6);
        assert!(result.is_some());
        assert_eq!(result.unwrap().0, "name");
    }

    #[test]
    fn prop_key_cursor_on_value_returns_none() {
        let line = r#"  "name": "value","#;
        // cursor at position 12 is inside "value"
        let result = get_json_property_key_at_position(line, 12);
        assert!(result.is_none());
    }

    #[test]
    fn prop_key_empty_line() {
        let result = get_json_property_key_at_position("", 0);
        assert!(result.is_none());
    }

    #[test]
    fn prop_key_string_without_colon() {
        let line = r#"  "just a string value""#;
        let result = get_json_property_key_at_position(line, 5);
        assert!(result.is_none());
    }

    #[test]
    fn prop_key_cursor_on_colon() {
        let line = r#"  "age": 25,"#;
        let result = get_json_property_key_at_position(line, 7);
        assert!(result.is_some());
        assert_eq!(result.unwrap().0, "age");
    }

    #[test]
    fn prop_key_multiple_keys_second() {
        // Not a realistic JSON line, but tests multi-match
        let line = r#""a": 1, "b": 2"#;
        let result = get_json_property_key_at_position(line, 9);
        assert!(result.is_some());
        assert_eq!(result.unwrap().0, "b");
    }

    // ========================================================================
    // Phase 4: build_schema_property_docs tests
    // ========================================================================

    #[test]
    fn docs_basic_string() {
        let schema = json!({ "type": "string" });
        let docs = build_schema_property_docs("name", &schema, "users", false);
        assert!(docs.contains("**\"name\"** — `string`"));
        assert!(docs.contains("**Required:** no"));
        assert!(docs.contains("*from users.schema.json*"));
    }

    #[test]
    fn docs_with_format() {
        let schema = json!({ "type": "string", "format": "email" });
        let docs = build_schema_property_docs("email", &schema, "users", true);
        assert!(docs.contains("**\"email\"** — `string` (`email`)"));
        assert!(docs.contains("**Required:** yes"));
    }

    #[test]
    fn docs_with_description() {
        let schema = json!({ "type": "string", "description": "User's email address" });
        let docs = build_schema_property_docs("email", &schema, "users", false);
        assert!(docs.contains("User's email address"));
    }

    #[test]
    fn docs_with_constraints() {
        let schema = json!({ "type": "string", "minLength": 1, "maxLength": 255 });
        let docs = build_schema_property_docs("name", &schema, "users", false);
        assert!(docs.contains("**Constraints:** minLength: 1, maxLength: 255"));
    }

    #[test]
    fn docs_with_enum() {
        let schema = json!({ "type": "string", "enum": ["admin", "user", "moderator"] });
        let docs = build_schema_property_docs("role", &schema, "users", false);
        assert!(docs.contains("**Enum:** `\"admin\"`, `\"user\"`, `\"moderator\"`"));
    }

    #[test]
    fn docs_with_example() {
        let schema = json!({ "type": "string", "format": "email", "example": "user@example.com" });
        let docs = build_schema_property_docs("email", &schema, "users", true);
        assert!(docs.contains("**Example:** `\"user@example.com\"`"));
    }

    #[test]
    fn docs_with_pattern() {
        let schema = json!({ "type": "string", "pattern": "^[a-z]+$" });
        let docs = build_schema_property_docs("slug", &schema, "posts", false);
        assert!(docs.contains("pattern: `^[a-z]+$`"));
    }

    #[test]
    fn docs_array_with_items() {
        let schema = json!({ "type": "array", "items": { "type": "string", "format": "uri" } });
        let docs = build_schema_property_docs("links", &schema, "posts", false);
        assert!(docs.contains("**Items:** `string` (`uri`)"));
    }

    #[test]
    fn docs_with_default() {
        let schema = json!({ "type": "boolean", "default": true });
        let docs = build_schema_property_docs("active", &schema, "users", false);
        assert!(docs.contains("**Default:** `true`"));
    }

    #[test]
    fn docs_with_min_max() {
        let schema = json!({ "type": "integer", "minimum": 1, "maximum": 12 });
        let docs = build_schema_property_docs("month", &schema, "payment", false);
        assert!(docs.contains("minimum: 1, maximum: 12"));
    }

    // ========================================================================
    // Phase 4: build_schema_detail_summary tests
    // ========================================================================

    #[test]
    fn detail_basic_type() {
        let schema = json!({ "type": "string" });
        let detail = build_schema_detail_summary(&schema, "users");
        assert!(detail.starts_with("string"));
        assert!(detail.contains("users"));
    }

    #[test]
    fn detail_with_format() {
        let schema = json!({ "type": "string", "format": "email" });
        let detail = build_schema_detail_summary(&schema, "users");
        assert!(detail.contains("string (email)"));
        assert!(detail.contains("users"));
    }

    #[test]
    fn detail_with_enum() {
        let schema = json!({ "type": "string", "enum": ["a", "b", "c"] });
        let detail = build_schema_detail_summary(&schema, "payment");
        assert!(detail.contains("string enum(3)"));
        assert!(detail.contains("payment"));
    }

    #[test]
    fn detail_with_range() {
        let schema = json!({ "type": "integer", "minimum": 1, "maximum": 12 });
        let detail = build_schema_detail_summary(&schema, "payment");
        assert!(detail.contains("integer [1..12]"));
        assert!(detail.contains("payment"));
    }

    #[test]
    fn detail_array_type() {
        let schema = json!({ "type": "array" });
        let detail = build_schema_detail_summary(&schema, "posts");
        assert!(detail.starts_with("array"));
        assert!(detail.contains("posts"));
    }

    // ========================================================================
    // Assertion Hover Tests
    // ========================================================================

    fn make_entry(asserts: Vec<AssertCacheResult>) -> EntryCacheResult {
        EntryCacheResult {
            index: 1,
            line: 1,
            end_line: 10,
            content_hash: String::new(),
            request: "GET https://example.com/posts".to_string(),
            success: asserts.iter().all(|a| a.success),
            status: Some(200),
            time_ms: 217,
            asserts,
            captures: vec![],
            response: None,
        }
    }

    #[test]
    fn assert_section_hover_all_passed() {
        let entry = make_entry(vec![
            AssertCacheResult {
                line: 5,
                success: true,
                message: None,
            },
            AssertCacheResult {
                line: 7,
                success: true,
                message: None,
            },
            AssertCacheResult {
                line: 8,
                success: true,
                message: None,
            },
        ]);
        let file_lines: Vec<&str> = vec![
            "# comment",                   // line 1
            "",                            // line 2
            "GET https://example.com",     // line 3
            "HTTP 200",                    // line 4
            "HTTP 200",                    // line 5
            "[Asserts]",                   // line 6
            "jsonpath \"$\" isCollection", // line 7
            "jsonpath \"$\" count > 0",    // line 8
            "",                            // line 9
        ];

        let result = format_assert_section_hover(&entry, &file_lines, "2026-01-28 00:51:11 UTC");
        assert!(result.is_some());
        let text = result.unwrap();
        assert!(text.contains("**Asserts: 3 passed** ✓"));
        assert!(text.contains("`GET https://example.com/posts`"));
        assert!(text.contains("HTTP 200"));
        assert!(text.contains("217ms"));
        assert!(text.contains("- ✓ `HTTP 200`"));
        assert!(text.contains("- ✓ `jsonpath \"$\" isCollection`"));
        assert!(text.contains("- ✓ `jsonpath \"$\" count > 0`"));
        assert!(text.contains("_Last run: 2026-01-28 00:51:11 UTC_"));
        // Should NOT contain failure marker
        assert!(!text.contains("✗"));
    }

    #[test]
    fn assert_section_hover_with_failure() {
        let entry = make_entry(vec![
            AssertCacheResult {
                line: 5,
                success: true,
                message: None,
            },
            AssertCacheResult {
                line: 7,
                success: true,
                message: None,
            },
            AssertCacheResult {
                line: 8,
                success: false,
                message: Some("actual value is 0".to_string()),
            },
        ]);
        let file_lines: Vec<&str> = vec![
            "",
            "",
            "",
            "",
            "HTTP 200",
            "[Asserts]",
            "jsonpath \"$\" isCollection",
            "jsonpath \"$\" count > 0",
            "",
        ];

        let result = format_assert_section_hover(&entry, &file_lines, "2026-01-28 00:51:11 UTC");
        let text = result.unwrap();
        assert!(text.contains("**Asserts: 2 passed, 1 failed** ✗"));
        assert!(text.contains("- ✗ `jsonpath \"$\" count > 0` — actual value is 0"));
    }

    #[test]
    fn assert_section_hover_empty_asserts() {
        let entry = make_entry(vec![]);
        let result = format_assert_section_hover(&entry, &[], "2026-01-28");
        assert!(result.is_none());
    }

    #[test]
    fn assert_line_hover_passed() {
        let entry = make_entry(vec![AssertCacheResult {
            line: 7,
            success: true,
            message: None,
        }]);
        let result = format_assert_line_hover(&entry, 7);
        let text = result.unwrap();
        assert!(text.contains("**Assertion passed** ✓"));
        assert!(text.contains("`GET https://example.com/posts`"));
        assert!(text.contains("HTTP 200"));
        assert!(text.contains("217ms"));
    }

    #[test]
    fn assert_line_hover_failed() {
        let entry = make_entry(vec![AssertCacheResult {
            line: 8,
            success: false,
            message: Some("actual value is 0".to_string()),
        }]);
        let result = format_assert_line_hover(&entry, 8);
        let text = result.unwrap();
        assert!(text.contains("**Assertion failed** ✗"));
        assert!(text.contains("actual value is 0"));
        assert!(text.contains("`GET https://example.com/posts`"));
    }

    #[test]
    fn assert_line_hover_no_match() {
        let entry = make_entry(vec![AssertCacheResult {
            line: 7,
            success: true,
            message: None,
        }]);
        let result = format_assert_line_hover(&entry, 99);
        assert!(result.is_none());
    }

    #[test]
    fn assert_line_hover_multiple_asserts_same_line() {
        let entry = make_entry(vec![
            AssertCacheResult {
                line: 5,
                success: true,
                message: None,
            },
            AssertCacheResult {
                line: 5,
                success: false,
                message: Some("wrong status".to_string()),
            },
        ]);
        let result = format_assert_line_hover(&entry, 5);
        let text = result.unwrap();
        assert!(text.contains("**Assertion passed** ✓"));
        assert!(text.contains("---"));
        assert!(text.contains("**Assertion failed** ✗"));
        assert!(text.contains("wrong status"));
    }
}

/// Formats Hurl source in-process with the hurlfmt crate. Returns `None` when the
/// content does not parse, so a broken file is never rewritten.
fn format_hurl(content: &str) -> Option<String> {
    let hurl_file = hurl_core::parser::parse_hurl_file(content).ok()?;
    Some(body_format::format_bodies(
        &hurlfmt::linter::lint_hurl_file(&hurl_file),
    ))
}

#[cfg(test)]
mod format_tests {
    use super::format_hurl;

    #[test]
    fn formats_in_process() {
        let out = format_hurl("GET   https://example.org\nHTTP   200\n").unwrap();
        assert_eq!(out, "GET https://example.org\nHTTP 200\n");
    }

    #[test]
    fn formats_crlf_files() {
        let out = format_hurl("GET   https://example.org\r\nHTTP   200\r\n").unwrap();
        assert_eq!(
            out.replace("\r\n", "\n"),
            "GET https://example.org\nHTTP 200\n"
        );
    }

    #[test]
    fn leaves_unparseable_content_alone() {
        assert!(format_hurl("GET\n{{{").is_none());
    }
}

#[cfg(test)]
mod unicode_position_tests {
    use super::*;

    #[test]
    fn columns_convert_between_utf16_and_bytes() {
        let line = "a é 🚀 b";
        assert_eq!(byte_col(line, 0), 0);
        assert_eq!(byte_col(line, 3), 4); // after "a é" (é is 2 bytes, 1 unit)
        assert_eq!(byte_col(line, 4), 5); // the emoji starts at unit 4, byte 5
        assert_eq!(byte_col(line, 5), 9); // inside the emoji's pair: next boundary
        assert_eq!(byte_col(line, 6), 9);
        assert_eq!(byte_col(line, 99), line.len());
        assert_eq!(utf16_col(line, 9), 6);
        assert_eq!(utf16_col(line, 6), 4); // mid-char byte: the char's start
    }

    /// Any non-ASCII character before the cursor used to panic (a UTF-16 column used as
    /// a byte index), which killed the server.
    #[tokio::test]
    async fn every_position_of_non_ascii_lines_is_answered() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".hurl")).unwrap();
        let text = "\u{feff}# 🚀 é\nGET {{host}}/🚀/é?q=𝕏\nX-Ü: 👍🏽 {{host}}\n{\"😀\": \"𝕏\"}\nHTTP 200\n[Asserts]\njsonpath \"$.😀\" == \"𝕏\"\n# @before 🚀.js\nGET http://x/é 🚀 {\n";
        let uri = Url::from_file_path(dir.path().join("u.hurl")).unwrap();
        let (service, _) = LspService::new(HurlLanguageServer::new);
        let server = service.inner();
        server
            .did_open(DidOpenTextDocumentParams {
                text_document: TextDocumentItem::new(uri.clone(), "hurl".into(), 1, text.into()),
            })
            .await;
        let _ = server.get_diagnostics(&uri, text).await;
        for (line, l) in text.lines().enumerate() {
            for character in 0..=(l.encode_utf16().count() as u32 + 1) {
                let at = TextDocumentPositionParams::new(
                    TextDocumentIdentifier::new(uri.clone()),
                    Position::new(line as u32, character),
                );
                let _ = server
                    .hover(HoverParams {
                        text_document_position_params: at.clone(),
                        work_done_progress_params: Default::default(),
                    })
                    .await;
                let _ = server
                    .completion(CompletionParams {
                        text_document_position: at.clone(),
                        work_done_progress_params: Default::default(),
                        partial_result_params: Default::default(),
                        context: None,
                    })
                    .await;
                let _ = server
                    .goto_definition(GotoDefinitionParams {
                        text_document_position_params: at,
                        work_done_progress_params: Default::default(),
                        partial_result_params: Default::default(),
                    })
                    .await;
            }
        }
    }

    /// The variables view's data: every variable with its sources, highest first, and the
    /// levels nearest first; secrets masked.
    #[tokio::test]
    async fn variables_request_lists_every_level_and_what_wins() {
        let tmp = tempfile::tempdir().unwrap();
        let ws = tmp.path();
        std::fs::create_dir_all(ws.join(".git")).unwrap();
        std::fs::create_dir_all(ws.join(".hurl")).unwrap();
        std::fs::write(ws.join(".hurl/.env"), "host=https://ws\nregion=eu\n").unwrap();
        std::fs::create_dir_all(ws.join("pets/.hurl")).unwrap();
        std::fs::write(ws.join("pets/.hurl/.env"), "host=https://pets\n").unwrap();
        std::fs::write(
            ws.join("pets/.hurl/settings.json"),
            r#"{"variables": {"secrets": {"token": "s3cret"}}}"#,
        )
        .unwrap();
        let (service, _) = LspService::new(HurlLanguageServer::new);
        let server = service.inner();
        let root = ws.join("pets");
        let v = server
            .variables_request(VariablesParams {
                root: root.to_string_lossy().to_string(),
            })
            .await
            .unwrap();
        let levels: Vec<&str> = v["levels"]
            .as_array()
            .unwrap()
            .iter()
            .map(|l| l.as_str().unwrap())
            .collect();
        assert_eq!(levels, vec![root.to_str().unwrap(), ws.to_str().unwrap()]);
        let var = |n: &str| {
            v["variables"]
                .as_array()
                .unwrap()
                .iter()
                .find(|x| x["name"] == n)
                .cloned()
                .unwrap_or_else(|| panic!("{n} in {v}"))
        };
        let host = var("host");
        assert_eq!(
            host["sources"][0]["value"], "https://pets",
            "the nearest level wins"
        );
        assert_eq!(host["sources"][0]["dir"], root.to_str().unwrap());
        assert_eq!(host["sources"][1]["value"], "https://ws");
        assert_eq!(host["sources"][1]["dir"], ws.to_str().unwrap());
        assert_eq!(var("region")["sources"][0]["dir"], ws.to_str().unwrap());
        let token = var("token");
        assert_eq!(token["sources"][0]["secret"], true);
        assert!(!token.to_string().contains("s3cret"), "secrets are masked");
    }

    /// After a method, the API's endpoints for that method come from the synced
    /// descriptions, with path parameters as tab stops.
    #[tokio::test]
    async fn endpoints_from_the_api_description_complete_after_the_method() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join(".hurl/schemas")).unwrap();
        std::fs::write(dir.path().join(".hurl/.env"), "base_url=http://localhost\n").unwrap();
        std::fs::write(
            dir.path().join(".hurl/schemas/operations.json"),
            r#"{"sources":[{"name":"pets","hostVariable":"pets_host"}],"operations":[{"id":"getPet","source":"pets","method":"GET","path":"/pets/{petId}"},{"id":"addPet","method":"POST","path":"/pets"}]}"#,
        )
        .unwrap();
        let uri = Url::from_file_path(dir.path().join("u.hurl")).unwrap();
        let (service, _) = LspService::new(HurlLanguageServer::new);
        let server = service.inner();
        let complete = |text: &'static str| {
            let uri = uri.clone();
            async move {
                // `|` marks the cursor (else the end of the line).
                let at_col = text.find('|').unwrap_or(text.len());
                let text = text.replace('|', "");
                server
                    .did_open(DidOpenTextDocumentParams {
                        text_document: TextDocumentItem::new(uri.clone(), "hurl".into(), 1, text),
                    })
                    .await;
                let at = TextDocumentPositionParams::new(
                    TextDocumentIdentifier::new(uri),
                    Position::new(0, at_col as u32),
                );
                let items = match server
                    .completion(CompletionParams {
                        text_document_position: at,
                        work_done_progress_params: Default::default(),
                        partial_result_params: Default::default(),
                        context: None,
                    })
                    .await
                    .unwrap()
                {
                    Some(CompletionResponse::Array(items)) => items,
                    Some(CompletionResponse::List(list)) => list.items,
                    None => vec![],
                };
                items
                    .into_iter()
                    .filter(|i| i.detail.as_deref().is_some_and(|d| d.ends_with("(API)")))
                    .map(|i| match i.text_edit {
                        Some(CompletionTextEdit::Edit(e)) => (
                            i.label,
                            i.filter_text.unwrap_or_default(),
                            e.new_text,
                            e.range.start.character,
                        ),
                        _ => (i.label, String::new(), String::new(), 0),
                    })
                    .collect::<Vec<_>>()
            }
        };
        let s =
            |a: &str, b: &str, c: &str, d: u32| (a.to_string(), b.to_string(), c.to_string(), d);
        // The source's host variable; path parameters as tab stops.
        assert_eq!(
            complete("GET ").await,
            vec![s(
                "/pets/{petId}",
                "/pets/{petId}",
                "{{pets_host}}/pets/${1:petId}",
                4
            )]
        );
        // Typed without a slash: matched without it (Neovim filters by prefix).
        assert_eq!(
            complete("GET pe").await,
            vec![s(
                "/pets/{petId}",
                "pets/{petId}",
                "{{pets_host}}/pets/${1:petId}",
                4
            )]
        );
        // No host variable for the source: the project's base URL variable, always put in.
        assert_eq!(
            complete("POST /p").await,
            vec![s("/pets", "/pets", "{{base_url}}/pets", 5)]
        );
        // Not inside a variable being typed, nor in front of the rest of a URL.
        assert!(complete("POST {{b").await.is_empty());
        assert!(complete("POST {{base_url}}").await.len() == 1);
        assert!(complete("GET {{|nope}}/pets/1").await.is_empty());
    }
}
