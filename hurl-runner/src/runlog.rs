//! The run log: every request a run sent, in order, and where each part of it came from.
//!
//! Hurl's report has one result per request of a file. A run does more: a hook calls other
//! files with `hurl.run()`, an `onError` handler sends a request again, hooks, `auth` and
//! the cookie jar change what goes out. The log keeps a [`Step`] for each of those, with
//! the parts of the request that was sent ([`Part`]): written in the file, or added,
//! changed or removed, and by what ([`By`]).
//!
//! `--json` has it as `log` of each file, and history as `<stamp>.log.jsonl` next to the
//! run. Secret values are masked when the log leaves this module ([`take`]).

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use hurl_embedded::{SentBodies, SentBody};
use hurl_script::{At, CookieEdit, Header, HookOutput, RequestEdits, RequestInfo};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::cookie_jar;
use crate::request_edit::WrittenRequest;

/// Steps kept for one run; a loop can make more, which are only counted.
const MAX_STEPS: usize = 5000;
/// Response bodies kept for steps that have no result of their own in the report
/// (`hurl.run()` calls and retried attempts), in bytes for the whole run.
const MAX_BODIES: usize = 16 * 1024 * 1024;

/// What put a value where it is.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct By {
    /// `file` (written in the `.hurl` file), `script`, `auth` and `settings`
    /// (`.hurl/settings.json`), `response` (a cookie or capture a response gave), `jar` (a
    /// cookie whose origin is not known), `variable` (an env file, a profile...), `call`
    /// (`vars` of a `hurl.run()`), `hand` (a person set it in an editor or with
    /// `hurl-tools cookies`) or `hurl` (Hurl and libcurl add it on their own).
    pub kind: String,
    /// The script, relative to its scripts folder.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub script: Option<String>,
    /// The line in `script`, else in the step's `.hurl` file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// The step (`login.hurl#1`) or the settings layer (`.hurl/.env`) it came from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub from: Option<String>,
    /// It was set by an earlier run.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub earlier: bool,
}

impl By {
    fn kind(kind: &str) -> Self {
        Self {
            kind: kind.into(),
            ..Default::default()
        }
    }

    pub fn file(line: usize) -> Self {
        Self {
            line: Some(line as u32),
            ..Self::kind("file")
        }
    }

    /// `script`, at the place V8 gave or else as a whole.
    pub fn script(script: &str, at: Option<&At>) -> Self {
        Self {
            script: Some(at.map_or(script, |a| &a.script).replace('\\', "/")),
            line: at.map(|a| a.line),
            ..Self::kind("script")
        }
    }

    pub fn hand() -> Self {
        Self::kind("hand")
    }

    pub fn auth() -> Self {
        Self::kind("auth")
    }

    pub fn response(step: &str) -> Self {
        Self {
            from: Some(step.into()),
            ..Self::kind("response")
        }
    }

    pub fn variable(layer: &str) -> Self {
        Self {
            from: Some(layer.into()),
            ..Self::kind("variable")
        }
    }

    pub fn call(at: Self) -> Self {
        Self {
            kind: "call".into(),
            ..at
        }
    }
}

impl std::fmt::Display for By {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        let from = self.from.as_deref().unwrap_or("a response");
        match (self.kind.as_str(), &self.script, self.line) {
            ("hand", ..) => f.write_str("set by hand"),
            ("response", ..) => write!(f, "set by {from}"),
            (_, Some(script), Some(line)) => write!(f, "set by {script}:{line}"),
            (_, Some(script), None) => write!(f, "set by {script}"),
            (kind, ..) => write!(f, "set by {kind}"),
        }
    }
}

/// One part of a request: what went out, and what it was before something changed it.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Part {
    /// `method`, `url`, `query`, `header`, `cookie` or `body`.
    pub part: &'static str,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    /// What was sent; none when it was removed, or for a body that is not text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<String>,
    /// What the file says, when that is not what was sent.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<String>,
    /// `written`, `added`, `changed` or `removed`.
    pub op: &'static str,
    pub by: By,
    /// The full size of a body, in bytes, when `value` is not all of it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size: Option<usize>,
}

/// A `{{name}}` the request uses.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Used {
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    pub by: By,
}

/// Something a hook changed outside the request.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Effect {
    /// `variable`, `saved` (a variable written to an env file), `secret` or `cookie`.
    pub what: &'static str,
    /// `set`, `delete` or `clear`.
    pub op: &'static str,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub value: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub before: Option<Value>,
    pub by: By,
}

/// One request of the run.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    pub id: u32,
    /// The step whose hook sent this one with `hurl.run()`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub parent: Option<u32>,
    /// The `hurl.run()` call, and its `key`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub called_by: Option<By>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// The hook that called it: `before`, `after` or `onError`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub phase: Option<String>,
    /// The file the run was asked for.
    #[serde(skip)]
    pub root: String,
    /// The step's own file.
    pub file: String,
    pub index: u32,
    pub line: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// 1, or more when the request was sent again.
    pub attempt: u32,
    /// The `onError` handler that had this attempt sent again.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub retried_by: Option<By>,
    /// What skipped the request, or stopped the file after it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ended_by: Option<By>,
    /// The parts of the request; empty when it was not sent.
    pub sent: Vec<Part>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub variables: Vec<Used>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub effects: Vec<Effect>,
    /// The position of the step's result among the file's `entries`...
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<usize>,
    /// ...or the result itself, when the report has none for it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub entry: Option<Value>,
}

#[derive(Default)]
struct Log {
    next: u32,
    steps: Vec<Step>,
    bodies: usize,
    /// Steps left out, by root file.
    dropped: BTreeMap<String, usize>,
    /// Bodies sent by files Hurl ran in one go.
    sent: Vec<SentBodies>,
    /// What set each cookie, by domain and name.
    cookies: Option<HashMap<(String, String), By>>,
}

static LOG: once_cell::sync::Lazy<Mutex<Log>> = once_cell::sync::Lazy::new(Default::default);

fn log<T>(f: impl FnOnce(&mut Log) -> T) -> T {
    f(&mut LOG.lock().unwrap_or_else(|e| e.into_inner()))
}

/// An id for a step that starts now: ids are in the order requests started.
pub fn next_id() -> u32 {
    log(|l| {
        l.next += 1;
        l.next
    })
}

/// Adds a finished step. One with an `entry` of its own keeps its response bodies while
/// the run's allowance lasts.
pub fn push(mut step: Step) {
    log(|l| {
        // The files' own requests are always kept: there are as many as someone wrote, and
        // the ones a loop runs are nested in them.
        if l.steps.len() >= MAX_STEPS && step.parent.is_some() {
            *l.dropped.entry(step.root).or_default() += 1;
            return;
        }
        for response in step
            .entry
            .iter_mut()
            .filter_map(|e| e.get_mut("calls").and_then(Value::as_array_mut))
            .flatten()
            .filter_map(|c| c["response"].as_object_mut())
        {
            for key in ["bodyText", "bodyBase64"] {
                let size = response.get(key).and_then(Value::as_str).map(str::len);
                let Some(size) = size else { continue };
                if l.bodies + size > MAX_BODIES {
                    response.remove(key);
                    response.insert("bodyTruncated".into(), size.into());
                } else {
                    l.bodies += size;
                }
            }
        }
        l.steps.push(step);
    });
}

/// Remembers the bodies sent by files that Hurl ran in one go.
pub fn keep_sent(sent: Vec<SentBodies>) {
    log(|l| l.sent.extend(sent));
}

/// The bodies of the next request of `file`, in the order they were sent.
pub fn next_sent(file: &str) -> Option<SentBodies> {
    log(|l| {
        let at = l.sent.iter().position(|s| s.file == file)?;
        Some(l.sent.remove(at))
    })
}

/// The log of `file` as JSON, taken out of the run's: `{ steps, dropped }`, or `None` when
/// it has none. Secrets are masked, also as they look inside an encoded body.
pub fn take(file: &str, secrets: &BTreeMap<String, String>) -> Option<Value> {
    let (mut steps, dropped) = log(|l| {
        let (mine, rest) = std::mem::take(&mut l.steps)
            .into_iter()
            .partition::<Vec<_>, _>(|s| s.root == file);
        l.steps = rest;
        (mine, l.dropped.remove(file).unwrap_or(0))
    });
    if steps.is_empty() {
        return None;
    }
    steps.sort_by_key(|s| s.id);
    let mut result = 0;
    for s in &mut steps {
        if s.parent.is_none() && s.entry.is_none() && s.result.is_none() {
            s.result = Some(result);
            result += 1;
        }
    }
    let masks = masks(secrets);
    let mut steps = serde_json::to_value(steps).ok()?;
    mask(&mut steps, &masks);
    let mut out = serde_json::json!({ "steps": steps });
    if dropped > 0 {
        out["dropped"] = dropped.into();
    }
    Some(out)
}

/// Every way a secret can look in what a run keeps, longest first: as it is, in JSON, and
/// percent-encoded as in a URL or a form.
pub(crate) fn masks(secrets: &BTreeMap<String, String>) -> Vec<String> {
    let mut out = BTreeSet::new();
    for s in secrets.values().filter(|s| !s.is_empty()) {
        out.insert(s.clone());
        let json = Value::String(s.clone()).to_string();
        out.insert(json[1..json.len() - 1].to_string());
        out.insert(url::form_urlencoded::byte_serialize(s.as_bytes()).collect());
        for keep in ["-._~", "-_"] {
            let encoded: String = s
                .bytes()
                .map(|b| match b {
                    b if b.is_ascii_alphanumeric() || keep.as_bytes().contains(&b) => {
                        (b as char).to_string()
                    }
                    b => format!("%{b:02X}"),
                })
                .collect();
            out.insert(encoded.clone());
            out.insert(encoded.replace("%20", "+"));
        }
    }
    let mut out: Vec<String> = out.into_iter().collect();
    out.sort_by_key(|s| std::cmp::Reverse(s.len()));
    out
}

/// `text` with every secret in it masked. The credentials of a `Basic` header are read too.
pub(crate) fn mask_text(text: &str, masks: &[String]) -> Option<String> {
    if let Some(encoded) = text.strip_prefix("Basic ") {
        use base64::Engine;
        let decoded = base64::engine::general_purpose::STANDARD.decode(encoded.trim());
        let decoded = decoded.unwrap_or_default();
        let decoded = String::from_utf8_lossy(&decoded);
        if masks.iter().any(|m| decoded.contains(m.as_str())) {
            return Some("Basic ***".into());
        }
    }
    let mut out: Option<String> = None;
    for m in masks {
        let now = out.as_deref().unwrap_or(text);
        if now.contains(m.as_str()) {
            out = Some(now.replace(m.as_str(), "***"));
        }
    }
    out
}

fn mask(value: &mut Value, masks: &[String]) {
    match value {
        Value::String(s) => {
            if let Some(masked) = mask_text(s, masks) {
                *s = masked;
            }
        }
        Value::Array(items) => items.iter_mut().for_each(|v| mask(v, masks)),
        Value::Object(map) => map.values_mut().for_each(|v| mask(v, masks)),
        _ => {}
    }
}

/// What [`parts`] reads to tell where the parts of a request came from.
pub struct Sending<'a> {
    pub written: Option<&'a WrittenRequest>,
    /// The changes, in order, with what made them; one of a hook knows its lines itself.
    pub edits: &'a [(By, RequestEdits)],
    /// The header `auth` in the settings adds to this request.
    pub auth_header: Option<&'a str>,
    /// Hurl's options from the settings, which can add headers.
    pub args: &'a [String],
    /// `request` of the request's first call in Hurl's report; none if it had no response.
    pub sent: Option<&'a Value>,
    /// The request as it was about to be sent.
    pub pending: &'a RequestInfo,
    pub body: Option<&'a SentBody>,
    pub secrets: &'a BTreeMap<String, String>,
}

/// Names of the headers that Hurl options such as `--header "X-Env: dev"` add.
fn headers_of_args(args: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    for (i, a) in args.iter().enumerate() {
        let value = args.get(i + 1).map(String::as_str).unwrap_or_default();
        match a.as_str() {
            "--header" | "-H" => {
                out.push(value.split(':').next().unwrap_or_default().trim().into())
            }
            "--user-agent" | "-A" => out.push("User-Agent".into()),
            "--user" | "-u" => out.push("Authorization".into()),
            "--compressed" => out.push("Accept-Encoding".into()),
            _ => {}
        }
    }
    out
}

fn names(list: &Value) -> Vec<(String, String)> {
    list.as_array()
        .into_iter()
        .flatten()
        .filter_map(|h| Some((h["name"].as_str()?.into(), h["value"].as_str()?.into())))
        .collect()
}

fn joined(list: &[Header], name: &str, same: fn(&str, &str) -> bool) -> Option<String> {
    let found: Vec<&str> = list
        .iter()
        .filter(|h| same(&h.name, name))
        .map(|h| h.value.as_str())
        .collect();
    (!found.is_empty()).then(|| found.join(", "))
}

/// The parts of a request that went out, and those that were removed from it.
pub fn parts(s: &Sending) -> Vec<Part> {
    let empty = WrittenRequest::default();
    let w = s.written.unwrap_or(&empty);
    let method_line = w.layout.method_line.max(1);
    let hide = |v: &str| crate::hooks::redact_secrets(v, s.secrets);
    let place = |by: &By, at: Option<&At>| match by.kind.as_str() {
        "script" => By::script(by.script.as_deref().unwrap_or_default(), at),
        _ => by.clone(),
    };
    // The last hook that set the method, URL or body.
    let setter = |part: &str, set: fn(&RequestEdits) -> bool| {
        s.edits
            .iter()
            .rev()
            .find(|(_, e)| set(e))
            .map(|(by, e)| place(by, e.at.get(part)))
    };
    let pairs = |list: &[Header]| {
        list.iter()
            .map(|h| (h.name.clone(), h.value.clone()))
            .collect::<Vec<_>>()
    };
    let mut out = Vec::new();

    let whole = |part, written: &str, sent: String, by: Option<By>| {
        let changed = by.is_some() && hide(written) != sent;
        Part {
            part,
            name: String::new(),
            before: changed.then(|| written.to_string()),
            value: Some(sent),
            op: if changed { "changed" } else { "written" },
            by: by
                .filter(|_| changed)
                .unwrap_or_else(|| By::file(method_line)),
            size: None,
        }
    };
    let sent = |key: &str, or: &str| {
        s.sent
            .and_then(|r| r[key].as_str())
            .map(str::to_string)
            .unwrap_or_else(|| hide(or))
    };
    let method = sent("method", &s.pending.method);
    out.push(whole(
        "method",
        &w.method,
        method,
        setter("method", |e| e.method.is_some()),
    ));
    let url = sent("url", &s.pending.url);
    let host = url::Url::parse(&url)
        .ok()
        .and_then(|u| u.host_str().map(str::to_string))
        .unwrap_or_default();
    out.push(whole(
        "url",
        &w.url,
        url,
        setter("url", |e| e.url.is_some()),
    ));

    let settings = headers_of_args(s.args);
    let list = |part: &'static str,
                sent: Vec<(String, String)>,
                written: &[Header],
                lines: Vec<(usize, String)>,
                edits: Vec<(By, &hurl_script::ParamEdit)>,
                same: fn(&str, &str) -> bool,
                other: &dyn Fn(&str) -> (&'static str, By)|
     -> Vec<Part> {
        let mut out = Vec::new();
        let mut line_of: Vec<Option<(usize, String)>> = lines.into_iter().map(Some).collect();
        for (name, value) in &sent {
            let of_name: Vec<_> = edits.iter().filter(|(_, e)| same(&e.name, name)).collect();
            let replaced = of_name.iter().any(|(_, e)| e.op != "add");
            let before = joined(written, name, same);
            let edit = of_name
                .iter()
                .rev()
                .find(|(_, e)| {
                    e.op != "delete" && e.value.as_deref().map(hide).as_ref() == Some(value)
                })
                .or_else(|| {
                    of_name
                        .iter()
                        .rev()
                        .find(|(_, e)| replaced && e.op != "delete")
                });
            let (op, by, before) = match (edit, before) {
                (Some((by, e)), Some(b)) if e.op == "set" => {
                    if hide(&b) == *value {
                        ("written", None, None)
                    } else {
                        ("changed", Some(by.clone()), Some(b))
                    }
                }
                (Some((by, _)), _) => ("added", Some(by.clone()), None),
                (None, Some(_)) => ("written", None, None),
                (None, None) => {
                    let (op, by) = other(name);
                    (op, Some(by), None)
                }
            };
            let by = by.unwrap_or_else(|| {
                // Each line of a name that is there more than once.
                let at = line_of
                    .iter_mut()
                    .find(|l| l.as_ref().is_some_and(|(_, n)| same(n, name)))
                    .and_then(Option::take);
                By::file(at.map_or(method_line, |(line, _)| line))
            });
            out.push(Part {
                part,
                name: name.clone(),
                value: Some(value.clone()),
                before,
                op,
                by,
                size: None,
            });
        }
        let mut gone = BTreeSet::new();
        for (by, e) in edits.iter().rev().filter(|(_, e)| e.op == "delete") {
            let still = sent.iter().any(|(n, _)| same(n, &e.name));
            let before = joined(written, &e.name, same);
            if !still && before.is_some() && gone.insert(e.name.to_ascii_lowercase()) {
                out.push(Part {
                    part,
                    name: e.name.clone(),
                    value: None,
                    before,
                    op: "removed",
                    by: by.clone(),
                    size: None,
                });
            }
        }
        out
    };

    let exact: fn(&str, &str) -> bool = |a, b| a == b;
    let no_case: fn(&str, &str) -> bool = |a, b| a.eq_ignore_ascii_case(b);
    let query = match s.sent {
        Some(r) => names(&r["query_string"]),
        None => pairs(&s.pending.query),
    };
    let url_setter = setter("url", |e| e.url.is_some());
    out.extend(list(
        "query",
        query,
        &w.query,
        w.layout
            .query_sections
            .iter()
            .flat_map(|(_, items)| items.clone())
            .collect(),
        s.edits
            .iter()
            .flat_map(|(by, e)| e.query.iter().map(|q| (place(by, q.at.as_ref()), q)))
            .collect(),
        exact,
        // A name the file has no parameter for came with a new URL, or is written encoded.
        &|_| match &url_setter {
            Some(by) => ("added", by.clone()),
            None => ("written", By::file(method_line)),
        },
    ));

    let headers = match s.sent {
        Some(r) => names(&r["headers"]),
        None => pairs(&s.pending.headers),
    };
    let body_setter = setter("body", |e| e.body.is_some());
    let json_body = s.edits.iter().any(|(_, e)| e.content_type.is_some());
    out.extend(list(
        "header",
        headers
            .into_iter()
            .filter(|(n, _)| !n.eq_ignore_ascii_case("cookie"))
            .collect(),
        &w.headers,
        w.layout.headers.clone(),
        s.edits
            .iter()
            .flat_map(|(by, e)| e.headers.iter().map(|h| (place(by, h.at.as_ref()), h)))
            .collect(),
        no_case,
        &|name| {
            let is = |n: &str| n.eq_ignore_ascii_case(name);
            let option = w.layout.option_headers.iter().find(|(_, n)| is(n));
            let basic = w.layout.basic_auth_line.filter(|_| is("Authorization"));
            if let Some(line) = basic.or(option.map(|(l, _)| *l)) {
                ("written", By::file(line))
            } else if s.auth_header.is_some_and(is)
                || (s.auth_header.is_some() && name.to_ascii_lowercase().starts_with("x-amz-"))
            {
                ("added", By::auth())
            } else if settings.iter().any(|n| is(n)) {
                ("added", By::kind("settings"))
            } else if let (true, Some(by)) = (json_body && is("Content-Type"), &body_setter) {
                ("added", by.clone())
            } else {
                ("added", By::kind("hurl"))
            }
        },
    ));

    let cookies = match s.sent {
        Some(r) => names(&r["cookies"]),
        None => pairs(&s.pending.cookies),
    };
    out.extend(list(
        "cookie",
        cookies,
        &w.cookies,
        w.layout.cookies.clone(),
        Vec::new(),
        exact,
        &|name| ("added", cookie_origin(&host, name)),
    ));

    let had_body = w.body.is_some() || w.layout.body.is_some() || w.layout.form_line.is_some();
    let text = match s.body {
        Some(b) => b.text.as_deref().map(hide),
        None => s.pending.body.as_deref().map(hide),
    };
    let size = s.body.map(|b| b.size).unwrap_or_default();
    if size > 0 || text.as_deref().is_some_and(|t| !t.is_empty()) {
        let before = w.body.as_deref().map(cut);
        let by = body_setter.filter(|_| before.as_deref().map(hide) != text);
        let line = w.layout.body.map(|(l, _)| l).or(w.layout.form_line);
        out.push(Part {
            part: "body",
            name: String::new(),
            size: Some(size).filter(|n| {
                text.as_deref().map_or(0, str::len) < *n
                    && text.as_deref().is_none_or(|t| !t.contains("***"))
            }),
            before: before.filter(|_| by.is_some()),
            op: match (&by, had_body) {
                (Some(_), true) => "changed",
                (Some(_), false) => "added",
                (None, _) => "written",
            },
            by: by.unwrap_or_else(|| By::file(line.unwrap_or(method_line))),
            value: text,
        });
    }
    out
}

/// Adds the steps of a file that Hurl ran in one go, from its result in the report.
pub fn add_plain(
    result: &Value,
    file: &str,
    mut vars: BTreeMap<String, Value>,
    sources: &BTreeMap<String, String>,
    auth: Option<&crate::auth::Applied>,
    args: &[String],
    secrets: &BTreeMap<String, String>,
) {
    let content = std::fs::read_to_string(file).unwrap_or_default();
    let lines: Vec<&str> = content.lines().collect();
    let says = crate::auth::requests(&content);
    let mut origins: BTreeMap<String, By> = BTreeMap::new();
    let mut last = (0, 0);
    let none = Vec::new();
    for (n, entry) in result["entries"]
        .as_array()
        .unwrap_or(&none)
        .iter()
        .enumerate()
    {
        let index = entry["index"].as_u64().unwrap_or(0) as u32;
        let line = entry["line"].as_u64().unwrap_or(0) as u32;
        let attempt = if last.0 == index { last.1 + 1 } else { 1 };
        last = (index, attempt);
        let written = crate::request_edit::written_request(&content, index, &vars);
        let name = crate::entry_name(&lines, line);
        let request = says.get((index as usize).wrapping_sub(1));
        let bodies = next_sent(file);
        let sent = Some(&entry["calls"][0]["request"]).filter(|r| !r.is_null());
        // No response: the request as the file has it.
        let pending = written
            .as_ref()
            .map_or_else(Default::default, |w| RequestInfo {
                method: w.method.clone(),
                url: w.url.clone(),
                headers: w.headers.clone(),
                query: w.query.clone(),
                cookies: w.cookies.clone(),
                body: w.body.clone(),
                ..Default::default()
            });
        let text = written.as_ref().map(|w| {
            let end = w.layout.end_line.min(lines.len());
            lines[w.layout.method_line.saturating_sub(1).min(end)..end].join("\n")
        });
        let step = crate::trace::step_path(Path::new(file), name.as_deref(), index);
        push(Step {
            id: next_id(),
            root: file.to_string(),
            file: file.to_string(),
            index,
            line,
            name,
            attempt,
            sent: parts(&Sending {
                written: written.as_ref(),
                edits: &[],
                auth_header: auth.and_then(|a| a.entry_header(request?)),
                args,
                sent,
                pending: &pending,
                body: bodies.as_ref().and_then(|b| b.calls.first()),
                secrets,
            }),
            variables: used(&text.unwrap_or_default(), &vars, &origins, sources),
            result: Some(n),
            ..Default::default()
        });
        cookies_received(entry, &step);
        for c in entry["captures"].as_array().into_iter().flatten() {
            if let Some(name) = c["name"].as_str() {
                vars.insert(name.to_string(), c["value"].clone());
                origins.insert(name.to_string(), By::response(&step));
            }
        }
    }
}

fn cut(text: &str) -> String {
    let mut end = text.len().min(hurl_embedded::SENT_BODY_LIMIT);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    text[..end].to_string()
}

/// What `script` changed outside the request; `before` has a variable's value until then.
pub fn effects(
    script: &str,
    out: &HookOutput,
    before: impl Fn(&str) -> Option<Value>,
    jar: &[hurl_script::JarCookie],
) -> Vec<Effect> {
    let mut list = Vec::new();
    for (name, value) in &out.vars {
        let old = before(name);
        let saved = out.persist.iter().any(|p| p.name == *name);
        list.push(Effect {
            what: if saved { "saved" } else { "variable" },
            op: "set",
            name: name.clone(),
            value: Some(value.clone()),
            before: old.filter(|o| o != value),
            by: By::script(script, out.places.vars.get(name)),
        });
    }
    for name in out.secrets.keys() {
        list.push(Effect {
            what: "secret",
            op: "set",
            name: name.clone(),
            value: None,
            before: None,
            by: By::script(script, out.places.secrets.get(name)),
        });
    }
    for (i, c) in out.cookies.iter().enumerate() {
        let by = By::script(script, out.places.cookies.get(i).and_then(|at| at.as_ref()));
        let old = |name: &str, domain: Option<&str>| {
            jar.iter()
                .find(|c| c.name == name && domain.is_none_or(|d| bare(&c.domain) == bare(d)))
                .map(|c| Value::String(c.value.clone()))
        };
        let (op, name, value, before) = match c {
            CookieEdit::Set { cookie } => (
                "set",
                cookie.name.clone(),
                Some(Value::String(cookie.value.clone())),
                old(&cookie.name, Some(&cookie.domain)).filter(|v| *v != cookie.value),
            ),
            CookieEdit::Delete { name, domain } => {
                ("delete", name.clone(), None, old(name, domain.as_deref()))
            }
            CookieEdit::Clear => ("clear", String::new(), None, None),
        };
        list.push(Effect {
            what: "cookie",
            op,
            name,
            value,
            before,
            by,
        });
    }
    list
}

/// The `{{name}}`s in `text`, with their values and origins.
pub fn used(
    text: &str,
    vars: &BTreeMap<String, Value>,
    origins: &BTreeMap<String, By>,
    sources: &BTreeMap<String, String>,
) -> Vec<Used> {
    let lines: Vec<&str> = text.lines().collect();
    crate::variable_uses(&lines, &BTreeMap::new(), sources)
        .into_iter()
        .map(|u| {
            let secret = u.source == "secret";
            Used {
                by: origins
                    .get(&u.name)
                    .cloned()
                    .unwrap_or_else(|| By::variable(&u.source)),
                value: vars
                    .get(&u.name)
                    .cloned()
                    .map(|v| if secret { "***".into() } else { v }),
                name: u.name,
            }
        })
        .collect()
}

// ---- What set each cookie ----

/// Where the origins of the cookies in `jar` are kept, next to it (`cookies.origins`): names
/// and steps, no values.
fn origins_file(jar: &Path) -> PathBuf {
    jar.with_extension("origins")
}

fn bare(domain: &str) -> String {
    domain.trim_start_matches('.').to_ascii_lowercase()
}

/// What set each cookie of `jar`, by its domain (with no leading dot) and name.
pub fn origins(jar: &Path) -> HashMap<(String, String), By> {
    let text = std::fs::read_to_string(origins_file(jar)).unwrap_or_default();
    let list: Vec<(String, String, By)> = serde_json::from_str(&text).unwrap_or_default();
    list.into_iter()
        .map(|(domain, name, by)| ((domain, name), by))
        .collect()
}

/// Reads what earlier runs know about the cookies of `jar`.
pub fn load_origins(jar: &Path) {
    let mut known = origins(jar);
    known.values_mut().for_each(|by| by.earlier = true);
    log(|l| l.cookies = Some(known));
}

/// Notes what set a cookie.
pub fn cookie_set(domain: &str, name: &str, by: By) {
    log(|l| {
        l.cookies
            .get_or_insert_with(Default::default)
            .insert((bare(domain), name.to_string()), by)
    });
}

/// What set a cookie of a domain, when that is known.
pub fn cookie_by(domain: &str, name: &str) -> Option<By> {
    let key = (bare(domain), name.to_string());
    log(|l| l.cookies.as_ref()?.get(&key).cloned())
}

/// Notes the cookies that the responses in `entry` (of Hurl's report) set.
pub fn cookies_received(entry: &Value, step: &str) {
    for call in entry["calls"].as_array().into_iter().flatten() {
        let host = call["request"]["url"]
            .as_str()
            .and_then(|u| url::Url::parse(u).ok())
            .and_then(|u| u.host_str().map(str::to_string))
            .unwrap_or_default();
        for c in call["response"]["cookies"].as_array().into_iter().flatten() {
            if let Some(name) = c["name"].as_str() {
                let domain = c["domain"].as_str().filter(|d| !d.is_empty());
                cookie_set(domain.unwrap_or(&host), name, By::response(step));
            }
        }
    }
}

fn cookie_origin(host: &str, name: &str) -> By {
    let host = host.to_ascii_lowercase();
    log(|l| {
        l.cookies
            .iter()
            .flatten()
            .filter(|((d, n), _)| n == name && (*d == host || host.ends_with(&format!(".{d}"))))
            .max_by_key(|((d, _), _)| d.len())
            .map(|(_, by)| by.clone())
    })
    .unwrap_or_else(|| By::kind("jar"))
}

/// Saves the origins of the cookies that are in `jar` now. Runs at the same
/// time take turns, so each keeps what the others noted.
pub fn save_origins(jar: &Path) -> std::io::Result<()> {
    use std::io::{Read, Seek, SeekFrom, Write};
    let mine = log(|l| l.cookies.clone()).unwrap_or_default();
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(origins_file(jar))?;
    file.lock()?;
    let mut text = String::new();
    file.read_to_string(&mut text)?;
    let list: Vec<(String, String, By)> = serde_json::from_str(&text).unwrap_or_default();
    let mut all: BTreeMap<(String, String), By> =
        list.into_iter().map(|(d, n, by)| ((d, n), by)).collect();
    all.extend(mine.into_iter().filter(|(_, by)| !by.earlier));
    let kept: BTreeSet<(String, String)> = cookie_jar::read(jar)
        .into_iter()
        .map(|c| (bare(&c.domain), c.name))
        .collect();
    let list: Vec<(String, String, By)> = all
        .into_iter()
        .filter(|(key, _)| kept.contains(key))
        .map(|((d, n), by)| {
            (
                d,
                n,
                By {
                    earlier: false,
                    ..by
                },
            )
        })
        .collect();
    file.seek(SeekFrom::Start(0))?;
    file.set_len(0)?;
    file.write_all(serde_json::to_string_pretty(&list)?.as_bytes())?;
    file.flush()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hurl_script::ParamEdit;

    fn edit(op: &str, name: &str, value: Option<&str>, line: u32) -> ParamEdit {
        ParamEdit {
            op: op.into(),
            name: name.into(),
            value: value.map(Into::into),
            at: Some(At {
                script: "sign.js".into(),
                line,
            }),
        }
    }

    fn find<'a>(parts: &'a [Part], part: &str, name: &str) -> &'a Part {
        parts
            .iter()
            .find(|p| p.part == part && p.name.eq_ignore_ascii_case(name))
            .unwrap_or_else(|| panic!("no {part} {name} in {parts:?}"))
    }

    #[test]
    fn tells_what_was_written_from_what_was_put_in() {
        let content = "POST http://h.test/a?page=1&old=x\nX-Keep: 1\nX-Env: dev\nX-Gone: bye\n[Cookies]\nmine: 1\n{\"a\": 1}\nHTTP 200\n";
        let vars = BTreeMap::new();
        let w = crate::request_edit::written_request(content, 1, &vars).unwrap();
        let edits = RequestEdits {
            headers: vec![
                edit("set", "x-env", Some("prod"), 3),
                edit("set", "X-New", Some("s3cret!"), 4),
                edit("delete", "X-Gone", None, 5),
                edit("set", "X-Keep", Some("1"), 6),
            ],
            query: vec![edit("set", "page", Some("2"), 7)],
            body: Some("{\"a\": 2}".into()),
            content_type: Some("application/json".into()),
            at: [(
                "body".to_string(),
                At {
                    script: "lib/body.js".into(),
                    line: 9,
                },
            )]
            .into(),
            ..Default::default()
        };
        let secrets = [("k".to_string(), "s3cret!".to_string())].into();
        let sent = serde_json::json!({
            "method": "POST", "url": "http://h.test/a?old=x&page=2",
            "query_string": [{"name": "old", "value": "x"}, {"name": "page", "value": "2"}],
            "headers": [
                {"name": "Host", "value": "h.test"}, {"name": "X-Keep", "value": "1"},
                {"name": "x-env", "value": "prod"}, {"name": "X-New", "value": "***"},
                {"name": "Authorization", "value": "Bearer ***"},
                {"name": "User-Agent", "value": "me"},
                {"name": "Cookie", "value": "mine=1; stray=2"},
                {"name": "Content-Type", "value": "application/json"}],
            "cookies": [{"name": "mine", "value": "1"}, {"name": "stray", "value": "2"}],
        });
        let body = SentBody {
            text: Some("{\"a\": 2}".into()),
            size: 8,
        };
        let got = parts(&Sending {
            written: Some(&w),
            edits: &[(By::script("sign.js", None), edits)],
            auth_header: Some("Authorization"),
            args: &["--user-agent".into(), "me".into()],
            sent: Some(&sent),
            pending: &RequestInfo::default(),
            body: Some(&body),
            secrets: &secrets,
        });
        let says = |part: &str, name: &str| {
            let p = find(&got, part, name);
            (
                p.op,
                p.by.kind.clone(),
                p.by.line,
                p.before.clone().unwrap_or_default(),
            )
        };
        let is = |op: &'static str, kind: &str, line: Option<u32>, before: &str| {
            (op, kind.to_string(), line, before.to_string())
        };
        assert_eq!(says("method", ""), is("written", "file", Some(1), ""));
        assert_eq!(says("query", "page"), is("changed", "script", Some(7), "1"));
        assert_eq!(says("query", "old"), is("written", "file", Some(1), ""));
        // Set to what it already was: still as written.
        assert_eq!(says("header", "X-Keep"), is("written", "file", Some(2), ""));
        assert_eq!(
            says("header", "X-Env"),
            is("changed", "script", Some(3), "dev")
        );
        assert_eq!(says("header", "X-New"), is("added", "script", Some(4), ""));
        assert_eq!(
            says("header", "X-Gone"),
            is("removed", "script", Some(5), "bye")
        );
        assert_eq!(says("header", "Host"), is("added", "hurl", None, ""));
        assert_eq!(
            says("header", "Authorization"),
            is("added", "auth", None, "")
        );
        assert_eq!(
            says("header", "User-Agent"),
            is("added", "settings", None, "")
        );
        assert_eq!(
            says("header", "Content-Type"),
            is("added", "script", Some(9), "")
        );
        assert_eq!(says("cookie", "mine"), is("written", "file", Some(6), ""));
        assert_eq!(says("cookie", "stray"), is("added", "jar", None, ""));
        assert_eq!(
            says("body", ""),
            is("changed", "script", Some(9), "{\"a\": 1}")
        );
        assert_eq!(
            find(&got, "body", "").by.script.as_deref(),
            Some("lib/body.js")
        );
        assert!(
            !got.iter().any(|p| p.name == "Cookie"),
            "cookies are parts of their own"
        );
    }

    #[test]
    fn masks_a_secret_however_it_is_encoded() {
        let secrets = [("p".to_string(), "p@ss \"w\"/~".to_string())].into();
        let mut v = serde_json::json!([
            "p@ss \"w\"/~",
            "{\"p\":\"p@ss \\\"w\\\"/~\"}",
            "password=p%40ss+%22w%22%2F%7E",
            "password=p%40ss%20%22w%22%2F~",
        ]);
        mask(&mut v, &masks(&secrets));
        assert_eq!(
            v,
            serde_json::json!(["***", "{\"p\":\"***\"}", "password=***", "password=***"])
        );
    }

    #[test]
    fn origins_follow_the_jar() {
        let dir = tempfile::tempdir().unwrap();
        let (jar, origins) = (dir.path().join("jar.txt"), dir.path().join("jar.origins"));
        std::fs::write(&jar, "a.test\tFALSE\t/\tFALSE\t0\tsid\t1\n").unwrap();
        std::fs::write(&origins, "not json").unwrap();
        cookie_set(".a.test", "sid", By::response("login.hurl#1"));
        cookie_set("a.test", "gone", By::response("login.hurl#1"));
        save_origins(&jar).unwrap();
        let saved = super::origins(&jar);
        assert_eq!(saved.len(), 1, "{saved:?}");
        assert_eq!(
            cookie_origin("api.a.test", "sid").from.as_deref(),
            Some("login.hurl#1")
        );
        assert_eq!(cookie_origin("nota.test", "sid").kind, "jar");
        assert!(!std::fs::read_to_string(&origins).unwrap().contains("\"1\""));
    }
}
