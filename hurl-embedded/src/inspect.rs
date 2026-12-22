//! Follows a request that runs in a child process ([`crate::self_command`]), for the
//! debugger: the child reports each step of the engine and waits where the debugger may
//! pause.
//!
//! The child writes one JSON [`Event`] per line to its standard output, after a marker only
//! this run knows, and reads the answers ([`Edit`]s) from its standard input. When its
//! input ends, the debugger is gone, and the child exits without sending anything more.

use std::io::{BufRead, BufReader, Error, Read, Write};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::STANDARD as BASE64;
use hurl::http;
use hurl::runner::inspect::{self, CheckKind, CheckStep, Draft, Observer};
use hurl::runner::{RunnerError, RunnerErrorKind, Value, VariableSet};
use hurl_core::ast::{SectionValue, SourceInfo};
use hurl_core::error::DisplaySourceError;
use hurl_core::text::Format;
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

use crate::Captured;

/// Environment variable that asks a child to report; its value is the line marker.
const INSPECT_ENV: &str = "HURL_TOOLS_INSPECT";

/// After the marker, on the line that holds a [`Captured`] instead of an [`Event`].
const CAPTURED: &str = "captured:";

/// Shown in place of a secret's value.
pub const SECRET_MASK: &str = "••••••";

/// Text longer than this is cut in what the child reports about captures and asserts.
const MAX_TEXT: usize = 64 * 1024;
/// Most items of a list or object that are reported.
const MAX_ITEMS: usize = 1000;

type Pairs = Vec<(String, String)>;

/// A request about to be sent, with secrets masked.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct RequestData {
    pub method: String,
    pub url: String,
    pub headers: Pairs,
    pub query: Pairs,
    pub form: Pairs,
    pub multipart: Vec<String>,
    pub cookies: Pairs,
    /// `None` when the body is not text.
    pub body: Option<String>,
    pub body_size: usize,
    pub content_type: Option<String>,
}

/// A change to a request that is about to be sent.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", tag = "field")]
pub enum Edit {
    Method { value: String },
    Url { value: String },
    Body { value: String },
    Header { index: usize, value: String },
    Query { index: usize, value: String },
    Form { index: usize, value: String },
    Cookie { index: usize, value: String },
}

impl Edit {
    fn apply(self, draft: &mut Draft) {
        let set = |list: &mut Pairs, index: usize, value: String| {
            if let Some(pair) = list.get_mut(index) {
                pair.1 = value;
            }
        };
        match self {
            Edit::Method { value } => draft.method = value,
            Edit::Url { value } => draft.url = value,
            Edit::Body { value } => draft.body = value.into_bytes(),
            Edit::Header { index, value } => set(&mut draft.headers, index, value),
            Edit::Query { index, value } => set(&mut draft.query, index, value),
            Edit::Form { index, value } => set(&mut draft.form, index, value),
            Edit::Cookie { index, value } => set(&mut draft.cookies, index, value),
        }
    }
}

/// How long a call had taken when each phase was done, in microseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TimingData {
    pub name_lookup: u64,
    pub connect: u64,
    /// The TLS handshake; 0 without one.
    pub app_connect: u64,
    pub pre_transfer: u64,
    pub start_transfer: u64,
    pub total: u64,
}

/// One request and its answer on the wire; a redirect that is followed makes several.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct CallData {
    pub method: String,
    pub url: String,
    /// The headers that were really sent, secrets masked.
    pub request_headers: Pairs,
    pub request_size: usize,
    pub status: u32,
    pub version: String,
    pub location: Option<String>,
    pub ip: String,
    pub response_size: usize,
    pub timings: TimingData,
    /// Subject, issuer and expiry of the server's certificate.
    pub certificate: Option<[Option<String>; 3]>,
}

/// A response as received, complete enough to evaluate queries on it later.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct ResponseData {
    version: u8,
    pub status: u32,
    pub headers: Pairs,
    body: String,
    duration_us: u64,
    url: String,
    ip: String,
    certificate: Option<CertificateData>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct CertificateData {
    subject: Option<String>,
    issuer: Option<String>,
    start_date: Option<chrono::DateTime<chrono::Utc>>,
    expire_date: Option<chrono::DateTime<chrono::Utc>>,
    serial_number: Option<String>,
    subject_alt_name: Option<String>,
    value: Option<String>,
}

impl ResponseData {
    fn new(r: &http::Response) -> Self {
        ResponseData {
            version: match r.version {
                http::HttpVersion::Http10 => 10,
                http::HttpVersion::Http11 => 11,
                http::HttpVersion::Http2 => 20,
                http::HttpVersion::Http3 => 30,
            },
            status: r.status,
            headers: r
                .headers
                .iter()
                .map(|h| (h.name.clone(), h.value.clone()))
                .collect(),
            body: BASE64.encode(&r.body),
            duration_us: r.duration.as_micros() as u64,
            url: r.url.raw(),
            ip: r.ip_addr.to_string(),
            certificate: r.certificate.as_ref().map(|c| CertificateData {
                subject: c.subject().cloned(),
                issuer: c.issuer().cloned(),
                start_date: c.start_date(),
                expire_date: c.expire_date(),
                serial_number: c.serial_number().cloned(),
                subject_alt_name: c.subject_alt_name().cloned(),
                value: c.value().map(str::to_string),
            }),
        }
    }

    /// The body as text, decompressed; `None` when it is not text.
    pub fn text(&self) -> Option<String> {
        self.response()?.text().ok()
    }

    /// How long the exchange took.
    pub fn duration(&self) -> Duration {
        Duration::from_micros(self.duration_us)
    }

    /// Stands in before there is a response, for expressions that only use variables.
    fn none() -> Self {
        ResponseData {
            version: 11,
            status: 0,
            headers: Vec::new(),
            body: String::new(),
            duration_us: 0,
            url: "http://localhost".into(),
            ip: String::new(),
            certificate: None,
        }
    }

    fn response(&self) -> Option<http::Response> {
        let mut headers = http::HeaderVec::new();
        for (name, value) in &self.headers {
            headers.push(http::Header::new(name, value));
        }
        Some(http::Response::new(
            match self.version {
                10 => http::HttpVersion::Http10,
                11 => http::HttpVersion::Http11,
                20 => http::HttpVersion::Http2,
                _ => http::HttpVersion::Http3,
            },
            self.status,
            headers,
            BASE64.decode(&self.body).ok()?,
            Duration::from_micros(self.duration_us),
            self.url.parse().ok()?,
            self.certificate.clone().map(|c| {
                http::Certificate::new(
                    c.subject,
                    c.issuer,
                    c.start_date,
                    c.expire_date,
                    c.serial_number,
                    c.subject_alt_name,
                    c.value.map(http::Pem::new),
                )
            }),
            http::IpAddr::new(self.ip.clone()),
        ))
    }
}

/// Where something is in the file: 1-based lines and columns, the end exclusive.
#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Span {
    pub line: usize,
    pub column: usize,
    pub end_line: usize,
    pub end_column: usize,
}

impl From<SourceInfo> for Span {
    fn from(s: SourceInfo) -> Self {
        Span {
            line: s.start.line,
            column: s.start.column,
            end_line: s.end.line,
            end_column: s.end.column,
        }
    }
}

/// A query or filter of a capture or assert, with what it gave.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StepData {
    pub span: Span,
    /// `None` when it found nothing, or failed.
    pub value: Option<Json>,
    /// Hurl's name for the value's type (`string`, `nodeset`, ...).
    pub kind: Option<String>,
    pub error: Option<String>,
}

/// A capture or assert, evaluated step by step.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct CheckData {
    /// `status`, `capture`, `header`, `body` or `assert`.
    pub kind: String,
    pub span: Span,
    /// The variable a capture sets.
    pub name: Option<String>,
    pub steps: Vec<StepData>,
    pub predicate: Option<Span>,
    /// Actual and expected, for a check without a query.
    pub compared: Option<(String, String)>,
    pub error: Option<String>,
}

/// What the engine is doing.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase", tag = "event")]
pub enum Event {
    /// About to send the request; waits for an answer. `attempt` counts from 1 and goes up
    /// with Hurl's own `retry` option.
    Request {
        attempt: u32,
        request: RequestData,
    },
    /// A line of libcurl's log.
    Wire {
        text: String,
    },
    Call {
        call: Box<CallData>,
    },
    /// The response is in, and its captures and asserts are evaluated; waits for an answer.
    Response {
        responses: Vec<ResponseData>,
        checks: Vec<CheckData>,
    },
}

impl Event {
    /// Replaces line numbers, for a file that ran as an edited copy.
    pub fn map_lines(&mut self, map: impl Fn(usize) -> usize) {
        let Event::Response { checks, .. } = self else {
            return;
        };
        let fix = |s: &mut Span| {
            s.line = map(s.line);
            s.end_line = map(s.end_line);
        };
        for check in checks {
            fix(&mut check.span);
            check.predicate.iter_mut().for_each(fix);
            check.steps.iter_mut().for_each(|s| fix(&mut s.span));
        }
    }

    /// Whether the child waits for an answer.
    fn waits(&self) -> bool {
        matches!(self, Event::Request { .. } | Event::Response { .. })
    }
}

// ---------------------------------------------------------------------------
// The child
// ---------------------------------------------------------------------------

struct Reporter {
    marker: String,
    attempt: u32,
    secrets: Vec<String>,
}

/// Reports to the parent process when it asked for it.
pub(crate) fn observe_if_asked() {
    if let Ok(marker) = std::env::var(INSPECT_ENV) {
        inspect::set_observer(Some(Box::new(Reporter {
            marker,
            attempt: 0,
            secrets: Vec::new(),
        })));
    }
}

/// Ends what a child reports: what it captured, for the parent alone (secrets included).
pub(crate) fn report_captured(captured: &Captured) {
    if let Ok(marker) = std::env::var(INSPECT_ENV) {
        let json = serde_json::to_string(captured).unwrap_or_default();
        let mut out = std::io::stdout().lock();
        let _ = out
            .write_all(format!("\n{marker}{CAPTURED}{json}\n").as_bytes())
            .and_then(|()| out.flush());
    }
}

impl Reporter {
    fn send(&self, event: &Event) -> Vec<Edit> {
        let json = serde_json::to_string(event).unwrap_or_default();
        let mut out = std::io::stdout().lock();
        let sent = out
            .write_all(format!("\n{}{json}\n", self.marker).as_bytes())
            .and_then(|()| out.flush());
        if sent.is_err() {
            std::process::exit(130);
        }
        if !event.waits() {
            return Vec::new();
        }
        let mut line = String::new();
        match std::io::stdin().lock().read_line(&mut line) {
            Ok(n) if n > 0 => serde_json::from_str(&line).unwrap_or_default(),
            // The debugger is gone.
            _ => std::process::exit(130),
        }
    }

    fn mask(&self, text: &str) -> String {
        mask(text, &self.secrets)
    }

    fn mask_pairs(&self, pairs: &[(String, String)]) -> Pairs {
        pairs
            .iter()
            .map(|(n, v)| (n.clone(), self.mask(v)))
            .collect()
    }
}

/// Replaces each of `secrets` in `text` with [`SECRET_MASK`].
pub fn mask(text: &str, secrets: &[String]) -> String {
    let mut text = text.to_string();
    for s in secrets.iter().filter(|s| !s.is_empty()) {
        if text.contains(s.as_str()) {
            text = text.replace(s.as_str(), SECRET_MASK);
        }
    }
    text
}

/// Secrets with the longest first, so one that contains another is masked whole.
fn secrets_of(variables: &VariableSet) -> Vec<String> {
    let mut secrets = variables.secrets();
    secrets.sort_by_key(|s| std::cmp::Reverse(s.len()));
    secrets
}

impl Observer for Reporter {
    fn request(&mut self, draft: &mut Draft, variables: &VariableSet) {
        self.attempt += 1;
        self.secrets = secrets_of(variables);
        let body = std::str::from_utf8(&draft.body).ok();
        let request = RequestData {
            method: draft.method.clone(),
            url: self.mask(&draft.url),
            headers: self.mask_pairs(&draft.headers),
            query: self.mask_pairs(&draft.query),
            form: self.mask_pairs(&draft.form),
            multipart: draft.multipart.iter().map(|p| self.mask(p)).collect(),
            cookies: self.mask_pairs(&draft.cookies),
            body: body.map(|b| self.mask(b)),
            body_size: draft.body.len(),
            content_type: draft.content_type.clone(),
        };
        let attempt = self.attempt;
        for edit in self.send(&Event::Request { attempt, request }) {
            edit.apply(draft);
        }
    }

    fn wire(&mut self, text: &str) {
        self.send(&Event::Wire {
            text: self.mask(text),
        });
    }

    fn call(&mut self, call: &http::Call) {
        let (request, response, t) = (&call.request, &call.response, &call.timings);
        let us = |d: Duration| d.as_micros() as u64;
        let headers: Pairs = request
            .headers
            .iter()
            .map(|h| (h.name.clone(), h.value.clone()))
            .collect();
        self.send(&Event::Call {
            call: Box::new(CallData {
                method: request.method.clone(),
                url: self.mask(&request.url.raw()),
                request_headers: self.mask_pairs(&headers),
                request_size: request.body.len(),
                status: response.status,
                version: response.version.to_string(),
                location: response
                    .headers
                    .get("Location")
                    .map(|h| self.mask(&h.value)),
                ip: response.ip_addr.to_string(),
                response_size: response.body.len(),
                timings: TimingData {
                    name_lookup: us(t.name_lookup),
                    connect: us(t.connect),
                    app_connect: us(t.app_connect),
                    pre_transfer: us(t.pre_transfer),
                    start_transfer: us(t.start_transfer),
                    total: us(t.total),
                },
                certificate: response.certificate.as_ref().map(|c| {
                    [
                        c.subject().cloned(),
                        c.issuer().cloned(),
                        c.expire_date().map(|d| d.to_string()),
                    ]
                }),
            }),
        });
    }

    fn response(
        &mut self,
        calls: &[http::Call],
        checks: &[inspect::Check],
        variables: &VariableSet,
    ) {
        // Captures marked `redact` are secrets from here on.
        self.secrets = secrets_of(variables);
        self.send(&Event::Response {
            responses: calls
                .iter()
                .map(|c| ResponseData::new(&c.response))
                .collect(),
            checks: checks
                .iter()
                .map(|c| CheckData::new(c, &self.secrets))
                .collect(),
        });
    }
}

impl CheckData {
    fn new(check: &inspect::Check, secrets: &[String]) -> Self {
        CheckData {
            kind: match check.kind {
                CheckKind::Status => "status",
                CheckKind::Capture => "capture",
                CheckKind::Header => "header",
                CheckKind::Body => "body",
                CheckKind::Assert => "assert",
            }
            .to_string(),
            span: check.source_info.into(),
            name: check.name.clone(),
            steps: check
                .steps
                .iter()
                .map(|s| StepData::new(s, check.redacted, secrets))
                .collect(),
            predicate: check.predicate.map(Into::into),
            compared: check
                .compared
                .as_ref()
                .map(|(a, e)| (cut(mask(a, secrets)), cut(mask(e, secrets)))),
            error: check
                .errors
                .first()
                .map(|e| cut(mask(&error_text(e), secrets))),
        }
    }
}

impl StepData {
    fn new(step: &CheckStep, redacted: bool, secrets: &[String]) -> Self {
        let (value, kind, error) = match &step.result {
            Ok(Some(_)) if redacted => (Some(Json::String(SECRET_MASK.into())), None, None),
            Ok(Some(v)) => (Some(json(v, secrets)), Some(v.kind().to_string()), None),
            Ok(None) => (None, None, None),
            Err(e) => (None, None, Some(cut(mask(&error_text(e), secrets)))),
        };
        StepData {
            span: step.source_info.into(),
            value,
            kind,
            error,
        }
    }
}

fn cut(mut text: String) -> String {
    if text.len() > MAX_TEXT {
        let mut end = MAX_TEXT;
        while !text.is_char_boundary(end) {
            end -= 1;
        }
        text.truncate(end);
        text.push('…');
    }
    text
}

/// A value as JSON for display: secrets masked, bytes as hex, very long ones cut.
fn json(value: &Value, secrets: &[String]) -> Json {
    match value {
        Value::String(s) => Json::String(cut(mask(s, secrets))),
        Value::Bytes(b) => {
            let hex: String = b.iter().take(32).map(|b| format!("{b:02x}")).collect();
            let more = if b.len() > 32 { "…" } else { "" };
            Json::String(format!("{} bytes: {hex}{more}", b.len()))
        }
        Value::List(items) => Json::Array(
            items
                .iter()
                .take(MAX_ITEMS)
                .map(|v| json(v, secrets))
                .collect(),
        ),
        Value::Object(items) => Json::Object(
            items
                .iter()
                .take(MAX_ITEMS)
                .map(|(k, v)| (k.clone(), json(v, secrets)))
                .collect(),
        ),
        Value::Nodeset(n) => Json::String(format!("{n} node{}", if *n == 1 { "" } else { "s" })),
        Value::Unit => Json::String("(something)".into()),
        other => other.to_json(&[]),
    }
}

/// One line on an error: what it is, and the values that made it.
fn error_text(e: &RunnerError) -> String {
    match &e.kind {
        RunnerErrorKind::AssertFailure {
            actual,
            expected,
            type_mismatch,
        } => {
            let types = if *type_mismatch {
                " (the types differ)"
            } else {
                ""
            };
            format!("actual {actual}, expected {expected}{types}")
        }
        RunnerErrorKind::AssertStatus { actual } => format!("actual status {actual}"),
        RunnerErrorKind::AssertVersion { actual } => format!("actual version {actual}"),
        RunnerErrorKind::AssertHeaderValueError { actual } => format!("actual {actual:?}"),
        RunnerErrorKind::AssertBodyDiffError { .. }
        | RunnerErrorKind::AssertBodyValueError { .. } => "the body differs".to_string(),
        _ => {
            // Without the file's lines the text is the message alone, after its carets.
            let detail = e.fixme(&[]).to_string(Format::Plain);
            let detail = detail
                .split_whitespace()
                .filter(|w| !w.chars().all(|c| c == '^'))
                .collect::<Vec<_>>()
                .join(" ");
            if detail.is_empty() {
                e.description()
            } else {
                format!("{}: {detail}", e.description())
            }
        }
    }
}

// ---------------------------------------------------------------------------
// The parent
// ---------------------------------------------------------------------------

/// Runs `command` (see [`crate::self_command`]) and calls `on_event` for each step. Where
/// the child waits, it goes on when `on_event` returns, with the changes it returned.
/// Returns the exit code, what Hurl wrote to standard error and what it captured. When `on_event` fails, the
/// child is stopped and nothing more is sent.
pub fn run_inspected(
    mut command: Command,
    on_event: &mut dyn FnMut(Event) -> std::io::Result<Vec<Edit>>,
) -> std::io::Result<(i32, String, Captured)> {
    let marker = format!(
        "hurl-inspect-{}-{:x}:",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default()
    );
    let mut child = command
        .env(INSPECT_ENV, &marker)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let result = follow(&mut child, &marker, on_event);
    if result.is_err() {
        let _ = child.kill();
    }
    let status = child.wait()?;
    let (stderr, captured) = result?;
    Ok((status.code().unwrap_or(3), stderr, captured))
}

fn follow(
    child: &mut Child,
    marker: &str,
    on_event: &mut dyn FnMut(Event) -> std::io::Result<Vec<Edit>>,
) -> std::io::Result<(String, Captured)> {
    let missing = || Error::other("the child has no pipes");
    let mut stdin = child.stdin.take().ok_or_else(missing)?;
    let stdout = child.stdout.take().ok_or_else(missing)?;
    let mut stderr = child.stderr.take().ok_or_else(missing)?;
    let errors = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = stderr.read_to_end(&mut bytes);
        String::from_utf8_lossy(&bytes).into_owned()
    });
    let mut reader = BufReader::new(stdout);
    let mut line = Vec::new();
    let mut captured = Captured::default();
    loop {
        line.clear();
        if reader.read_until(b'\n', &mut line)? == 0 {
            break;
        }
        let Some(event) = line.strip_prefix(marker.as_bytes()) else {
            continue;
        };
        if let Some(json) = event.strip_prefix(CAPTURED.as_bytes()) {
            captured = serde_json::from_slice(json)?;
            continue;
        }
        let event: Event = serde_json::from_slice(event)?;
        let waits = event.waits();
        let edits = on_event(event)?;
        if waits {
            let answer = serde_json::to_string(&edits)?;
            stdin.write_all(format!("{answer}\n").as_bytes())?;
            stdin.flush()?;
        }
    }
    Ok((errors.join().unwrap_or_default(), captured))
}

// ---------------------------------------------------------------------------
// Expressions typed in the debugger
// ---------------------------------------------------------------------------

/// Variables for [`evaluate`]: names, values, and which are secret.
fn variable_set(
    variables: &std::collections::BTreeMap<String, Json>,
    secrets: &std::collections::BTreeMap<String, String>,
) -> VariableSet {
    let mut set = VariableSet::new();
    for (name, value) in variables {
        let value = match value {
            // Read as Hurl reads `--variable`: `7` is a number.
            Json::String(s) => crate::cli::options::variables::parse_value(
                s,
                crate::cli::options::variables::TypeKind::Inferred,
            )
            .unwrap_or_else(|_| Value::String(s.clone())),
            Json::Bool(b) => Value::Bool(*b),
            Json::Null => Value::Null,
            Json::Number(n) => match n.as_i64() {
                Some(i) => Value::Number(hurl::runner::Number::Integer(i)),
                None => match n.as_f64() {
                    Some(f) => Value::Number(hurl::runner::Number::Float(f)),
                    None => Value::String(n.to_string()),
                },
            },
            other => Value::String(other.to_string()),
        };
        set.insert(name.clone(), value);
    }
    for (name, value) in secrets {
        set.insert_secret(name.clone(), value.clone());
    }
    set
}

/// Whether `text` starts like a Hurl query (`jsonpath`, `header`, `status`, ...).
pub fn is_query(text: &str) -> bool {
    let word = text.split_whitespace().next().unwrap_or("");
    QUERIES.iter().any(|(q, _)| *q == word)
}

/// Hurl's queries, and whether each takes an argument.
pub const QUERIES: &[(&str, bool)] = &[
    ("status", false),
    ("version", false),
    ("url", false),
    ("ip", false),
    ("header", true),
    ("cookie", true),
    ("body", false),
    ("bytes", false),
    ("rawbytes", false),
    ("xpath", true),
    ("jsonpath", true),
    ("regex", true),
    ("sha256", false),
    ("md5", false),
    ("variable", true),
    ("duration", false),
    ("redirects", false),
    ("certificate", true),
];

/// Hurl's filters.
pub const FILTERS: &[&str] = &[
    "base64Decode",
    "base64Encode",
    "base64UrlSafeDecode",
    "base64UrlSafeEncode",
    "charsetDecode",
    "count",
    "dateFormat",
    "daysAfterNow",
    "daysBeforeNow",
    "first",
    "htmlEscape",
    "htmlUnescape",
    "jsonpath",
    "last",
    "location",
    "nth",
    "regex",
    "replace",
    "replaceRegex",
    "split",
    "toDate",
    "toFloat",
    "toHex",
    "toInt",
    "toString",
    "urlDecode",
    "urlEncode",
    "urlQueryParam",
    "utf8Decode",
    "utf8Encode",
    "xpath",
];

/// Evaluates a Hurl query with its filters (`jsonpath "$.items" count`), or a whole assert
/// (`jsonpath "$.items" count == 3`), on responses the engine reported. Spans in the result
/// count columns from the start of `text`.
pub fn evaluate(
    text: &str,
    responses: &[ResponseData],
    variables: &std::collections::BTreeMap<String, Json>,
    secrets: &std::collections::BTreeMap<String, String>,
) -> Result<CheckData, String> {
    let text = text.trim();
    let mut responses: Vec<http::Response> =
        responses.iter().filter_map(|r| r.response()).collect();
    if responses.is_empty() && text.starts_with("variable ") {
        responses.extend(ResponseData::none().response());
    }
    if responses.is_empty() {
        return Err("No response yet: step over a request first".into());
    }
    let responses: Vec<&http::Response> = responses.iter().collect();
    let variables = variable_set(variables, secrets);
    let known = secrets_of(&variables);
    let mut cache = inspect::Cache::default();

    // Alone it parses as a capture, with a predicate as an assert.
    let capture = format!("GET http://x\nHTTP *\n[Captures]\nx: {text}\n");
    let mut check = match hurl_core::parser::parse_hurl_file(&capture) {
        Ok(file) => {
            let sections = file.entries.iter().filter_map(|e| e.response.as_ref());
            let capture = sections
                .flat_map(|r| &r.sections)
                .find_map(|s| match &s.value {
                    SectionValue::Captures(c) => c.first(),
                    _ => None,
                })
                .ok_or("Not a Hurl query")?;
            let (check, _) =
                inspect::check_capture(capture, &responses, &variables, &mut cache, true);
            let mut check = CheckData::new(&check, &known);
            for step in &mut check.steps {
                step.span.column = step.span.column.saturating_sub(3);
                step.span.end_column = step.span.end_column.saturating_sub(3);
            }
            // A query that finds nothing is an answer here, not an error.
            if check.steps.iter().all(|s| s.error.is_none()) {
                check.error = None;
            }
            check
        }
        Err(_) => {
            let assert = format!("GET http://x\nHTTP *\n[Asserts]\n{text}\n");
            let file = hurl_core::parser::parse_hurl_file(&assert).map_err(|e| {
                let detail = e.fixme(&[]).to_string(Format::Plain);
                let detail = detail.replace('^', "");
                format!(
                    "Not a Hurl query: {} at column {}",
                    detail.split_whitespace().collect::<Vec<_>>().join(" "),
                    e.pos.column
                )
            })?;
            let sections = file.entries.iter().filter_map(|e| e.response.as_ref());
            let assert = sections
                .flat_map(|r| &r.sections)
                .find_map(|s| match &s.value {
                    SectionValue::Asserts(a) => a.first(),
                    _ => None,
                })
                .ok_or("Not a Hurl query")?;
            let here = std::env::current_dir().unwrap_or_default();
            let context = hurl::util::path::ContextDir::new(&here, &here);
            let check =
                inspect::check_assert(assert, &responses, &variables, &mut cache, &context, true);
            CheckData::new(&check, &known)
        }
    };
    check.span = Span::default();
    Ok(check)
}

/// Fills in the templates of `text` as the engine would (`{{host}}`, `{{newUuid}}`).
/// Secrets are masked unless `reveal` is set.
pub fn render(
    text: &str,
    variables: &std::collections::BTreeMap<String, Json>,
    secrets: &std::collections::BTreeMap<String, String>,
    reveal: bool,
) -> Result<String, String> {
    let set = variable_set(variables, secrets);
    let mut out = String::new();
    // One placeholder at a time, so the text around them can be anything.
    let mut rest = text;
    while let Some(start) = rest.find("{{") {
        let Some(len) = rest[start..].find("}}") else {
            break;
        };
        let placeholder = &rest[start..start + len + 2];
        out.push_str(&rest[..start]);
        let file = format!("GET http://x\nX: {placeholder}\n");
        let file = hurl_core::parser::parse_hurl_file(&file)
            .map_err(|_| format!("{placeholder} is not a Hurl expression"))?;
        let value = file
            .entries
            .first()
            .and_then(|e| e.request.headers.first())
            .map(|h| &h.value)
            .ok_or_else(|| format!("{placeholder} is not a Hurl expression"))?;
        out.push_str(&inspect::render(value, &set).map_err(|e| match &e.kind {
            RunnerErrorKind::TemplateVariableNotDefined { name } => {
                format!("No variable '{name}' here.")
            }
            _ => error_text(&e),
        })?);
        rest = &rest[start + len + 2..];
    }
    out.push_str(rest);
    Ok(if reveal {
        out
    } else {
        mask(&out, &secrets_of(&set))
    })
}
