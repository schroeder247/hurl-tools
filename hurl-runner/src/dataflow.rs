//! How data moves through one .hurl file: which request (or hook) produces each variable
//! and cookie, which ones read it, and which inputs come from outside the file.
//!
//! This is the Rust twin of the VS Code extension's `dataFlow.ts` (the pipeline view). Both
//! are checked against the same fixtures in `editors/vscode/src/test/fixtures/dataflow/`, so
//! the editor's graph, `hurl-tools mcp` and the CLI agree.

use once_cell::sync::Lazy;
use regex::Regex;
use serde::Serialize;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};

pub const HTTP_METHODS: &[&str] = &[
    "GET", "HEAD", "POST", "PUT", "DELETE", "CONNECT", "OPTIONS", "TRACE", "PATCH", "QUERY",
];

static METHOD_LINE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^\s*([A-Z][A-Z0-9_-]*)\s+(\S.*?)\s*$").unwrap());
static STATUS_LINE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^\s*HTTP(/[\d.]+)?\s+(\d{3}|\*)\s*(#.*)?$").unwrap());
static SECTION: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^\s*\[([A-Za-z]+)\]\s*(#.*)?$").unwrap());
static URL_COMMENT: Lazy<Regex> = Lazy::new(|| Regex::new(r"\s+#.*$").unwrap());
/// A variable that a request's `[Options]` set, for it and the requests after it.
static VARIABLE_OPTION: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^\s*variable\s*:\s*([A-Za-z_][\w-]*)\s*=").unwrap());
static CAPTURE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^\s*([A-Za-z_][A-Za-z0-9_-]*)\s*:").unwrap());
static KEY: Lazy<Regex> = Lazy::new(|| Regex::new(r"^\s*([A-Za-z_][\w.-]*)\s*:").unwrap());
static VARIABLE: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\{\{\s*([A-Za-z_][A-Za-z0-9_-]*)\s*\}\}").unwrap());
static HOOK: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"^\s*#\s*@(before|after|onError)\s+(\S+)").unwrap());

/// One request/response entry. Lines are 0-based, as in the editor.
#[derive(Debug, Clone, Serialize)]
pub struct Entry {
    pub index: usize,
    pub line: usize,
    #[serde(rename = "endLine")]
    pub end_line: usize,
    pub method: String,
    pub url: String,
    pub captures: Vec<String>,
    pub uses: Vec<String>,
}

fn method_line(text: &str) -> Option<(String, String)> {
    let m = METHOD_LINE.captures(text)?;
    let method = m[1].to_string();
    let target = URL_COMMENT.replace(&m[2], "").into_owned();
    // Any upper-case word before a URL-ish token is a request line in Hurl; require a known
    // method or a URL/template target, so body text is not taken for one.
    if HTTP_METHODS.contains(&method.as_str())
        || target.starts_with("http://")
        || target.starts_with("https://")
        || target.starts_with("{{")
    {
        Some((method, target))
    } else {
        None
    }
}

fn collect_uses(raw: &str, entry: Option<&mut Entry>) {
    if let Some(e) = entry {
        for m in VARIABLE.captures_iter(raw) {
            let name = m[1].to_string();
            if !e.uses.contains(&name) {
                e.uses.push(name);
            }
        }
    }
}

/// Splits Hurl source into entries. Multi-line bodies (```) and comments are skipped.
pub fn parse_entries(text: &str) -> Vec<Entry> {
    let lines: Vec<&str> = split_lines(text);
    let mut entries: Vec<Entry> = Vec::new();
    let mut in_multiline = false;
    let mut section = String::new();
    let mut status_seen = false;

    let close = |entries: &mut Vec<Entry>, up_to: isize| {
        if let Some(cur) = entries.last_mut() {
            let mut end = up_to;
            while end > cur.line as isize && lines[end as usize].trim().is_empty() {
                end -= 1;
            }
            cur.end_line = end.max(0) as usize;
        }
    };

    for (i, raw) in lines.iter().enumerate() {
        let trimmed = raw.trim();
        if !in_multiline && (trimmed.starts_with('#') || trimmed.is_empty()) {
            continue;
        }
        // A body starts with its fence; an assert has one after its predicate (body == ```).
        let inside = in_multiline;
        in_multiline ^= raw.matches("```").count() % 2 == 1;
        if inside || trimmed.starts_with("```") {
            collect_uses(raw, entries.last_mut());
            continue;
        }
        if let Some((method, url)) = method_line(raw) {
            close(&mut entries, i as isize - 1);
            entries.push(Entry {
                index: entries.len() + 1,
                line: i,
                end_line: i,
                method,
                url,
                captures: Vec::new(),
                uses: Vec::new(),
            });
            section.clear();
            status_seen = false;
            collect_uses(raw, entries.last_mut());
            continue;
        }
        let Some(cur) = entries.last_mut() else {
            continue;
        };
        if STATUS_LINE.is_match(raw) {
            status_seen = true;
            section.clear();
        } else if let Some(s) = SECTION.captures(raw) {
            section = s[1].to_string();
        } else if section == "Captures" && status_seen {
            if let Some(c) = CAPTURE.captures(raw) {
                let name = c[1].to_string();
                if !cur.captures.contains(&name) {
                    cur.captures.push(name);
                }
            }
        }
        collect_uses(raw, Some(cur));
    }
    close(&mut entries, lines.len() as isize - 1);
    entries
}

fn split_lines(text: &str) -> Vec<&str> {
    // Like JavaScript's split(/\r?\n/): a trailing newline gives a last empty line.
    text.split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l))
        .collect()
}

/// A short label such as `GET /users/{{id}}`.
pub fn entry_label(e: &Entry) -> String {
    static LEAD_VAR: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"^\{\{\s*[A-Za-z_][\w-]*\s*\}\}").unwrap());
    static ORIGIN: Lazy<Regex> = Lazy::new(|| Regex::new(r"^https?://[^/]+").unwrap());
    let url = LEAD_VAR.replace(&e.url, "");
    let url = ORIGIN.replace(&url, "");
    format!("{} {}", e.method, if url.is_empty() { "/" } else { &url })
}

/// What a hook script does with variables, cookies and other files.
#[derive(Debug, Clone, Default, Serialize, PartialEq)]
pub struct ScriptUse {
    pub writes: Vec<String>,
    pub reads: Vec<String>,
    pub runs: Vec<String>,
    pub cookies: Vec<String>,
    pub persists: Vec<String>,
}

fn uniq(items: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for i in items {
        if !out.contains(&i) {
            out.push(i);
        }
    }
    out
}

/// Variables a hook script sets and reads, the files it runs with `hurl.run`, the cookies
/// it sets and the variables it saves to `.env`.
pub fn script_use(text: &str) -> ScriptUse {
    static SET: Lazy<Regex> =
        Lazy::new(|| Regex::new(r#"\bvars\.(?:set|persist)\(\s*["'`]([\w.-]+)["'`]"#).unwrap());
    static GET: Lazy<Regex> =
        Lazy::new(|| Regex::new(r#"\bvars\.get\(\s*["'`]([\w.-]+)["'`]"#).unwrap());
    // `variables.x = ...` writes, `variables.x` (or `variables.x == ...`) reads.
    static DOT: Lazy<Regex> =
        Lazy::new(|| Regex::new(r"\bvariables\.([A-Za-z_]\w*)\b(\s*=(=?))?").unwrap());
    static INDEX: Lazy<Regex> =
        Lazy::new(|| Regex::new(r#"\bvariables\[\s*["'`]([\w.-]+)["'`]\s*\](\s*=(=?))?"#).unwrap());
    static STEPS: Lazy<Regex> = Lazy::new(|| Regex::new(r"\bsteps\.([A-Za-z_]\w*)").unwrap());
    static RUN: Lazy<Regex> =
        Lazy::new(|| Regex::new(r#"\bhurl\.run\(\s*["'`]([^"'`]+)["'`]"#).unwrap());
    static COOKIE: Lazy<Regex> =
        Lazy::new(|| Regex::new(r#"\bcookies\.set\(\s*["'`]([^"'`;=\s]+)["'`]"#).unwrap());
    static PERSIST: Lazy<Regex> =
        Lazy::new(|| Regex::new(r#"\bvars\.persist\(\s*["'`]([\w.-]+)["'`]"#).unwrap());

    let all =
        |re: &Regex| -> Vec<String> { re.captures_iter(text).map(|c| c[1].to_string()).collect() };
    let assigned = |re: &Regex, write: bool| -> Vec<String> {
        re.captures_iter(text)
            .filter(|c| {
                let is_write = c.get(2).is_some() && c.get(3).is_none_or(|m| m.as_str().is_empty());
                is_write == write
            })
            .map(|c| c[1].to_string())
            .collect()
    };
    let writes = uniq(
        all(&SET)
            .into_iter()
            .chain(assigned(&DOT, true))
            .chain(assigned(&INDEX, true)),
    );
    let reads = uniq(
        all(&GET)
            .into_iter()
            .chain(assigned(&DOT, false))
            .chain(assigned(&INDEX, false)),
    );
    let steps = uniq(all(&STEPS)).into_iter().map(|s| format!("steps.{s}"));
    ScriptUse {
        writes,
        reads: reads.into_iter().chain(steps).collect(),
        runs: uniq(all(&RUN)),
        cookies: uniq(all(&COOKIE)),
        persists: uniq(all(&PERSIST)),
    }
}

#[derive(Debug, Clone, Serialize)]
pub struct FlowHook {
    pub phase: String,
    pub script: String,
    pub line: usize,
    #[serde(flatten)]
    pub uses: ScriptUse,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowNode {
    pub index: usize,
    pub label: String,
    pub line: usize,
    pub reads: Vec<String>,
    pub captures: Vec<String>,
    pub hooks: Vec<FlowHook>,
    pub cookies_sent: Vec<String>,
    pub cookies_set: Vec<String>,
    pub values: BTreeMap<String, String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FlowInput {
    pub name: String,
    pub used_by: Vec<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub r#where: Option<Value>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct FlowEdge {
    pub from: usize,
    pub to: usize,
    pub variable: String,
    pub kind: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
}

#[derive(Debug, Clone, Serialize)]
pub struct DataFlow {
    pub nodes: Vec<FlowNode>,
    pub inputs: Vec<FlowInput>,
    pub edges: Vec<FlowEdge>,
}

fn cookie_names(header: &str) -> Vec<String> {
    header
        .split(';')
        .map(|p| p.split('=').next().unwrap_or("").trim().to_string())
        .filter(|s| !s.is_empty())
        .collect()
}

fn header_values<'a>(headers: &'a Value, name: &str) -> Vec<&'a str> {
    headers
        .as_array()
        .into_iter()
        .flatten()
        .filter(|h| {
            h["name"]
                .as_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(name))
        })
        .filter_map(|h| h["value"].as_str())
        .collect()
}

/// Builds the data flow of `text`. `script` returns a hook script's source by name,
/// `where_` where an outside variable is defined, and `result` the last run's entry (Hurl's
/// JSON report shape: `calls`, `captures`) by 1-based request line.
pub fn build_data_flow(
    text: &str,
    script: &dyn Fn(&str) -> Option<String>,
    where_: &dyn Fn(&str) -> Option<Value>,
    result: &dyn Fn(usize) -> Option<Value>,
) -> DataFlow {
    let lines = split_lines(text);
    let entries = parse_entries(text);
    let mut nodes = Vec::new();
    let mut edges: Vec<FlowEdge> = Vec::new();
    let mut inputs: Vec<(String, Vec<usize>)> = Vec::new();
    let mut producer: HashMap<String, (usize, &'static str, usize)> = HashMap::new();
    let mut cookie_setter: HashMap<String, usize> = HashMap::new();

    let use_var = |edges: &mut Vec<FlowEdge>,
                   inputs: &mut Vec<(String, Vec<usize>)>,
                   producer: &HashMap<String, (usize, &'static str, usize)>,
                   entry: usize,
                   v: &str| {
        match producer.get(v) {
            Some(&(from, kind, line)) if from != entry => {
                if !edges
                    .iter()
                    .any(|e| e.from == from && e.to == entry && e.variable == v)
                {
                    edges.push(FlowEdge {
                        from,
                        to: entry,
                        variable: v.to_string(),
                        kind,
                        line: Some(line),
                    });
                }
            }
            Some(_) => {}
            None => match inputs.iter_mut().find(|(n, _)| n == v) {
                Some((_, users)) => {
                    if !users.contains(&entry) {
                        users.push(entry);
                    }
                }
                None => inputs.push((v.to_string(), vec![entry])),
            },
        }
    };

    for e in &entries {
        let mut hooks: Vec<FlowHook> = Vec::new();
        let mut i = e.line as isize - 1;
        while i >= 0 && lines[i as usize].trim_start().starts_with('#') {
            if let Some(m) = HOOK.captures(lines[i as usize]) {
                hooks.insert(
                    0,
                    FlowHook {
                        phase: m[1].to_string(),
                        script: m[2].to_string(),
                        line: i as usize,
                        uses: script_use(&script(&m[2]).unwrap_or_default()),
                    },
                );
            }
            i -= 1;
        }
        let mut static_cookies: Vec<String> = Vec::new();
        let mut capture_line: HashMap<String, usize> = HashMap::new();
        let mut section = String::new();
        for (i, line) in lines
            .iter()
            .enumerate()
            .take(e.end_line + 1)
            .skip(e.line + 1)
        {
            if let Some(s) = SECTION.captures(line) {
                section = s[1].to_string();
                continue;
            }
            if let Some(k) = KEY.captures(line) {
                if section == "Cookies" {
                    static_cookies.push(k[1].to_string());
                } else if section == "Captures" {
                    capture_line.insert(k[1].to_string(), i);
                }
            }
            if section == "Options" {
                if let Some(v) = VARIABLE_OPTION.captures(line) {
                    producer.insert(v[1].to_string(), (e.index, "capture", i));
                }
            }
        }
        let r = result(e.line + 1);
        let calls: Vec<Value> = r
            .as_ref()
            .and_then(|r| r["calls"].as_array().cloned())
            .unwrap_or_default();
        let mut sent: Vec<String> = uniq(static_cookies);
        let add = |set: &mut Vec<String>, c: String| {
            if !set.contains(&c) {
                set.push(c);
            }
        };
        if let Some(call) = calls.last() {
            for c in call["request"]["cookies"].as_array().into_iter().flatten() {
                if let Some(n) = c["name"].as_str() {
                    add(&mut sent, n.to_string());
                }
            }
            for v in header_values(&call["request"]["headers"], "cookie") {
                for n in cookie_names(v) {
                    add(&mut sent, n);
                }
            }
        }
        let mut set: Vec<String> = Vec::new();
        for c in &calls {
            for v in header_values(&c["response"]["headers"], "set-cookie") {
                add(
                    &mut set,
                    v.split('=').next().unwrap_or("").trim().to_string(),
                );
            }
        }

        for h in hooks.iter().filter(|h| h.phase == "before") {
            for c in &h.uses.cookies {
                add(&mut sent, c.clone());
                add(&mut set, c.clone());
            }
            for v in h.uses.reads.iter().filter(|v| !v.starts_with("steps.")) {
                use_var(&mut edges, &mut inputs, &producer, e.index, v);
            }
            for v in &h.uses.writes {
                producer.insert(v.clone(), (e.index, "hook", h.line));
            }
        }
        for v in &e.uses {
            use_var(&mut edges, &mut inputs, &producer, e.index, v);
        }
        for c in &sent {
            if let Some(&from) = cookie_setter.get(c) {
                if from != e.index {
                    edges.push(FlowEdge {
                        from,
                        to: e.index,
                        variable: c.clone(),
                        kind: "cookie",
                        line: None,
                    });
                }
            }
        }
        for v in &e.captures {
            producer.insert(
                v.clone(),
                (e.index, "capture", *capture_line.get(v).unwrap_or(&e.line)),
            );
        }
        for h in hooks.iter().filter(|h| h.phase == "after") {
            for c in &h.uses.cookies {
                add(&mut set, c.clone());
            }
            for v in h.uses.reads.iter().filter(|v| !v.starts_with("steps.")) {
                use_var(&mut edges, &mut inputs, &producer, e.index, v);
            }
            for v in &h.uses.writes {
                producer.insert(v.clone(), (e.index, "hook", h.line));
            }
        }
        for c in &set {
            cookie_setter.insert(c.clone(), e.index);
        }
        let values: BTreeMap<String, String> = r
            .as_ref()
            .and_then(|r| r["captures"].as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|c| {
                let name = c["name"].as_str()?.to_string();
                let v = match &c["value"] {
                    Value::String(s) => s.clone(),
                    other => other.to_string(),
                };
                Some((name, v))
            })
            .collect();
        nodes.push(FlowNode {
            index: e.index,
            label: entry_label(e),
            line: e.line,
            reads: e.uses.clone(),
            captures: e.captures.clone(),
            hooks,
            cookies_sent: sent,
            cookies_set: set,
            values,
        });
    }
    DataFlow {
        nodes,
        inputs: inputs
            .into_iter()
            .map(|(name, used_by)| FlowInput {
                r#where: where_(&name),
                name,
                used_by,
            })
            .collect(),
        edges,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// The same fixtures the extension's dataFlow.test.ts checks: both sides must produce
    /// the expected JSON, so the editor's graph and the MCP server agree.
    #[test]
    fn matches_the_extension_fixtures() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../editors/vscode/src/test/fixtures/dataflow");
        let mut checked = 0;
        for entry in std::fs::read_dir(&dir).unwrap() {
            let path = entry.unwrap().path();
            if path.extension().and_then(|e| e.to_str()) != Some("hurl") {
                continue;
            }
            let text = std::fs::read_to_string(&path).unwrap();
            let scripts = dir.join("scripts");
            let results: Value = std::fs::read_to_string(path.with_extension("results.json"))
                .ok()
                .and_then(|t| serde_json::from_str(&t).ok())
                .unwrap_or(Value::Null);
            let flow = build_data_flow(
                &text,
                &|name| std::fs::read_to_string(scripts.join(name)).ok(),
                &|_| None,
                &|line| results.get(line.to_string()).cloned(),
            );
            let expected: Value = serde_json::from_str(
                &std::fs::read_to_string(path.with_extension("expected.json")).unwrap(),
            )
            .unwrap();
            assert_eq!(
                serde_json::to_value(&flow).unwrap(),
                expected,
                "{}",
                path.display()
            );
            checked += 1;
        }
        assert!(checked >= 3, "fixtures found: {checked}");
    }

    #[test]
    fn script_use_reads_and_writes() {
        let u = script_use(
            "vars.set('a', 1); variables.b = 2; if (variables.c == 3) {} variables['d'] = 4; \
             vars.get(\"e\"); steps.login.response; hurl.run('x.hurl'); cookies.set('sid', 'v'); vars.persist('p', 1)",
        );
        assert_eq!(u.writes, ["a", "p", "b", "d"]);
        assert_eq!(u.reads, ["e", "c", "steps.login"]);
        assert_eq!(u.runs, ["x.hurl"]);
        assert_eq!(u.cookies, ["sid"]);
        assert_eq!(u.persists, ["p"]);
    }
}
