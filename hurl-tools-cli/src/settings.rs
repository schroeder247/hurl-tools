//! `hurl-tools settings`: every setting of `.hurl/settings.json` with the value a run uses
//! and where it comes from (a profile, the project, a level above, or the default).
//!
//! The settings page of the VS Code extension and `:Hurl settings` in Neovim both draw
//! `--json`, so they agree with each other and with a run. What exists, its type, default and
//! description come from the published JSON schema; this file only adds names and an order.

use anyhow::{bail, Result};
use hurl_runner::levels;
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::path::{Path, PathBuf};

use crate::check::{escape_pointer, Spans};

pub const SCHEMA: &str = include_str!("../../editors/vscode/schemas/hurl.settings.schema.json");

/// A section's schema key and title, and its groups of keys.
type Section = (
    &'static str,
    &'static str,
    &'static [(&'static str, &'static [&'static str])],
);

/// The sections in the order a page shows them: schema key, title, and groups of keys. Keys
/// that no group names come last, so a new setting still shows.
const SECTIONS: &[Section] = &[
    (
        "http",
        "HTTP",
        &[
            ("Redirects", &["location", "locationTrusted", "maxRedirs"]),
            (
                "Timeouts and limits",
                &["connectTimeout", "maxTime", "limitRate", "maxFilesize"],
            ),
            (
                "Headers",
                &["headers", "noHeaders", "userAgent", "compressed"],
            ),
            (
                "TLS and certificates",
                &[
                    "insecure",
                    "cacert",
                    "cert",
                    "key",
                    "pinnedpubkey",
                    "tlsMin",
                    "tlsMax",
                    "sslNoRevoke",
                ],
            ),
            (
                "Proxy and network",
                &[
                    "proxy",
                    "noproxy",
                    "proxyHeaders",
                    "connectTo",
                    "resolve",
                    "unixSocket",
                    "ipv4",
                    "ipv6",
                    "httpVersion",
                    "pathAsIs",
                ],
            ),
            (
                "Hurl's own auth options",
                &["user", "digest", "ntlm", "negotiate", "awsSigv4"],
            ),
        ],
    ),
    (
        "run",
        "Runs",
        &[
            ("Retries", &["retry", "retryInterval"]),
            ("Values from earlier runs", &["savedValues"]),
            (
                "Order and speed",
                &[
                    "parallel",
                    "jobs",
                    "delay",
                    "repeat",
                    "fromEntry",
                    "toEntry",
                ],
            ),
            (
                "Asserts and failures",
                &[
                    "continueOnError",
                    "ignoreAsserts",
                    "noJsonpathCoercion",
                    "test",
                ],
            ),
        ],
    ),
    (
        "auth",
        "Auth",
        &[
            ("Method", &["method", "flow"]),
            (
                "Credentials",
                &[
                    "username",
                    "password",
                    "token",
                    "value",
                    "in",
                    "name",
                    "clientId",
                    "clientSecret",
                    "refreshToken",
                    "secret",
                    "accessKeyId",
                    "secretAccessKey",
                    "sessionToken",
                ],
            ),
            (
                "Getting a token",
                &[
                    "tokenUrl",
                    "authorizationUrl",
                    "deviceAuthorizationUrl",
                    "scopes",
                    "audience",
                    "clientAuth",
                    "redirectUri",
                    "redirectPort",
                    "pkce",
                    "tokenParams",
                    "authParams",
                    "algorithm",
                    "claims",
                    "expiresIn",
                    "keyId",
                    "region",
                    "service",
                ],
            ),
            (
                "Where it goes",
                &["apply.header", "apply.format", "apply.query"],
            ),
            (
                "Client certificate",
                &[
                    "certificate.cert",
                    "certificate.key",
                    "certificate.password",
                ],
            ),
        ],
    ),
    (
        "variables",
        "Variables and secrets",
        &[(
            "",
            &[
                "inline",
                "files",
                "requiredSecrets",
                "secretsFile",
                "secrets",
            ],
        )],
    ),
    ("cookies", "Cookies", &[("", &["enabled", "persist"])]),
    (
        "scripts",
        "Script hooks",
        &[(
            "",
            &["before", "after", "onError", "maxRetries", "timeoutMs"],
        )],
    ),
    ("files", "Files", &[("", &["patterns", "root"])]),
    (
        "output",
        "Terminal output",
        &[(
            "",
            &[
                "verbose",
                "verbosity",
                "veryVerbose",
                "includeHeaders",
                "color",
                "pretty",
            ],
        )],
    ),
    ("reports", "Reports", &[]),
    ("history", "Run history", &[]),
    ("sync", "API sync", &[]),
    (
        "mcp",
        "AI agents",
        &[("", &["hosts", "mutating", "scripts"])],
    ),
    ("netrc", "Netrc", &[]),
    ("inherit", "Workspace", &[]),
    ("profiles", "Profiles", &[]),
];

/// Settings that a profile can hold too, and their name there. `auth` and `mcp` keep theirs.
const IN_PROFILE: &[(&str, &str)] = &[("http.insecure", "insecure"), ("run.retry", "retry")];

/// Settings whose plain text is a secret. Only `{{variables}}` and references are shown.
const SENSITIVE: &[&str] = &[
    "http.user",
    "auth.password",
    "auth.token",
    "auth.value",
    "auth.clientSecret",
    "auth.refreshToken",
    "auth.secret",
    "auth.secretAccessKey",
    "auth.sessionToken",
    "auth.certificate.password",
    "auth.certificate.key",
    "auth.tokenParams",
    "auth.authParams",
];

/// Other spellings of a setting that has a row already.
const ALIASES: &[&str] = &["auth.key", "auth.authUrl"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Kind {
    Boolean,
    Integer,
    Number,
    String,
    Enum,
    /// Strings. One string alone means a list of one.
    List,
    /// Text, `{"secret": "NAME"}` or `{"env": "NAME"}`.
    Credential,
    /// Names with values.
    Map,
    /// Too deep for one control: edited in the file, or by a command of its own.
    Object,
}

/// One setting, from the schema.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Setting {
    /// `http.maxTime`
    pub key: String,
    pub path: Vec<String>,
    /// Its place under `profiles.<name>`, when a profile can set it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile_path: Option<Vec<String>>,
    pub title: String,
    pub section: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub group: String,
    pub kind: Kind,
    pub description: String,
    #[serde(skip_serializing_if = "Value::is_null")]
    pub default: Value,
    #[serde(rename = "enum", skip_serializing_if = "Vec::is_empty")]
    pub choices: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub enum_descriptions: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub minimum: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub maximum: Option<i64>,
    /// What each item of a list must match.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pattern: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub example: Option<String>,
    /// The auth methods that use it (`oauth2 password`: with that flow); empty for all.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub methods: Vec<String>,
    /// Lists of every level add up instead of the nearest one winning.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub adds_up: bool,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub sensitive: bool,
}

/// A place a setting can be stored, strongest first.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Layer {
    /// 0 for the project itself, 1 for the level above it, and so on.
    pub level: usize,
    pub dir: PathBuf,
    pub file: PathBuf,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub profile: Option<String>,
    /// Whether runs read it: a level, or the selected profile.
    pub active: bool,
    #[serde(skip)]
    value: Value,
    #[serde(skip)]
    pointer: String,
}

fn text(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

fn strings(v: Option<&Value>) -> Vec<String> {
    v.and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|x| x.as_str().map(str::to_string))
        .collect()
}

fn dotted(path: &[&str]) -> Vec<String> {
    path.iter().map(|s| s.to_string()).collect()
}

/// `connectTimeout` as words: "Connect timeout".
fn title(name: &str) -> String {
    let special = match name {
        "awsSigv4" => "AWS Signature V4",
        "cacert" => "CA certificate",
        "cert" | "certificate.cert" => "Client certificate",
        "key" | "certificate.key" => "Client certificate key",
        "certificate.password" => "Client certificate password",
        "pinnedpubkey" => "Pinned public key",
        "noproxy" => "No proxy for",
        "ipv4" => "IPv4 only",
        "ipv6" => "IPv6 only",
        "ntlm" => "NTLM",
        "httpVersion" => "HTTP version",
        "tlsMin" => "Lowest TLS version",
        "tlsMax" => "Highest TLS version",
        "sslNoRevoke" => "Skip certificate revocation checks",
        "maxRedirs" => "Max redirects",
        "location" => "Follow redirects",
        "locationTrusted" => "Follow redirects and send credentials",
        "insecure" => "Allow insecure TLS",
        "noHeaders" => "Headers to leave out",
        "ignoreAsserts" => "Skip asserts",
        "noJsonpathCoercion" => "No JSONPath coercion",
        "pathAsIs" => "Path as is",
        "json" => "JSON",
        "html" => "HTML",
        "junit" => "JUnit",
        "tap" => "TAP",
        "curlExport" => "cURL export",
        "timeoutMs" => "Timeout (ms)",
        "maxSizeMb" => "Max size (MB)",
        "pkce" => "PKCE",
        "apply.header" => "Header",
        "apply.format" => "Header format",
        "apply.query" => "Query parameter",
        "inline" => "Variables",
        "sources" => "API descriptions",
        "in" => "Send the key in",
        _ => "",
    };
    if !special.is_empty() {
        return special.to_string();
    }
    let mut out = String::new();
    for (i, c) in name.chars().enumerate() {
        if i == 0 {
            out.extend(c.to_uppercase());
        } else if c.is_ascii_uppercase() {
            out.push(' ');
            out.push(c.to_ascii_lowercase());
        } else {
            out.push(c);
        }
    }
    out.replace(" uri", " URI")
        .replace(" url", " URL")
        .replace(" id", " ID")
}

/// The auth methods a key's description names before its colon ("basic, digest: password"),
/// and the rest of it. `oauth2 password` is a method with one flow.
fn methods(key: &str, description: &str) -> (Vec<String>, String) {
    let known = [
        "basic", "bearer", "apiKey", "oauth2", "jwt", "awsSigv4", "digest", "ntlm",
    ];
    if key.starts_with("auth.apply.") {
        let of: &[&str] = if key == "auth.apply.format" {
            &["bearer", "oauth2", "jwt", "apiKey"]
        } else {
            &["bearer", "oauth2", "jwt"]
        };
        return (dotted(of), description.to_string());
    }
    if let Some((names, rest)) = description.split_once(": ") {
        let names: Vec<&str> = names.split(", ").collect();
        if names
            .iter()
            .all(|n| n.split(' ').next().is_some_and(|m| known.contains(&m)))
        {
            let mut rest = rest.chars();
            let first = rest.next().map(|c| c.to_uppercase().to_string());
            return (dotted(&names), first.unwrap_or_default() + rest.as_str());
        }
    }
    (Vec::new(), description.to_string())
}

/// Every setting the schema has, in page order.
pub fn catalog() -> Vec<Setting> {
    let schema: Value = serde_json::from_str(SCHEMA).expect("bundled schema parses");
    let mut out = Vec::new();
    for (section, _, groups) in SECTIONS {
        let node = &schema["properties"][*section];
        // `auth`: the object form of the schema's shared definition.
        let node = if *section == "auth" {
            &schema["$defs"]["auth"]["oneOf"][1]
        } else {
            node
        };
        let mut found: Vec<Setting> = Vec::new();
        match node.get("properties").and_then(Value::as_object) {
            Some(props) => {
                for (name, spec) in props {
                    // Small objects show their keys; `auth.apply`, `auth.certificate`.
                    match spec.get("properties").and_then(Value::as_object) {
                        Some(inner) => {
                            for (n, s) in inner {
                                found.push(setting(section, &[name, n], s, &schema));
                            }
                        }
                        None => found.push(setting(section, &[name], spec, &schema)),
                    }
                }
            }
            None => found.push(setting(section, &[], node, &schema)),
        }
        found.retain(|s| !ALIASES.contains(&s.key.as_str()));
        let place = |s: &Setting| {
            let name = s.path[1..].join(".");
            let mut n = 0;
            for (group, keys) in *groups {
                for k in *keys {
                    if *k == name {
                        return (n, group.to_string());
                    }
                    n += 1;
                }
            }
            (usize::MAX, String::new())
        };
        for s in &mut found {
            s.group = place(s).1;
        }
        found.sort_by_key(|s| place(s).0);
        out.extend(found);
    }
    out
}

fn setting(section: &str, names: &[&str], spec: &Value, schema: &Value) -> Setting {
    let mut path = vec![section.to_string()];
    path.extend(dotted(names));
    let key = path.join(".");
    let reference = spec.get("$ref").and_then(Value::as_str).unwrap_or("");
    let choices = strings(spec.get("enum"));
    let one_of_list = spec["oneOf"]
        .as_array()
        .is_some_and(|o| o.iter().any(|x| x["type"] == "array"));
    let kind = match spec["type"].as_str() {
        _ if reference.ends_with("/credential") => Kind::Credential,
        _ if !choices.is_empty() => Kind::Enum,
        _ if one_of_list => Kind::List,
        Some("boolean") => Kind::Boolean,
        Some("integer") => Kind::Integer,
        Some("number") => Kind::Number,
        Some("string") => Kind::String,
        Some("array") if spec["items"]["type"] == "string" => Kind::List,
        Some("object") if key != "profiles" && key != "auth.claims" => Kind::Map,
        _ => Kind::Object,
    };
    let mut description = text(spec, "description");
    if description.is_empty() && !reference.is_empty() {
        description = text(
            schema
                .pointer(reference.trim_start_matches('#'))
                .unwrap_or(&Value::Null),
            "description",
        );
    }
    let (methods, description) = if section == "auth" {
        methods(&key, &description)
    } else {
        (Vec::new(), description)
    };
    let example = spec["examples"].get(0).map(|e| match e {
        Value::Array(a) => a
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join("\n"),
        Value::String(s) => s.clone(),
        other => other.to_string(),
    });
    let profile_path = IN_PROFILE
        .iter()
        .find(|(k, _)| *k == key)
        .map(|(_, p)| dotted(&[p]))
        .or_else(|| (section == "auth" || section == "mcp").then(|| path.clone()));
    Setting {
        title: title(&if names.is_empty() {
            section.to_string()
        } else {
            names.join(".")
        }),
        profile_path,
        section: section.to_string(),
        group: String::new(),
        kind,
        description,
        default: spec.get("default").cloned().unwrap_or(Value::Null),
        choices,
        enum_descriptions: strings(spec.get("enumDescriptions")),
        minimum: spec["minimum"].as_i64(),
        maximum: spec["maximum"].as_i64(),
        pattern: spec["items"]["pattern"].as_str().map(str::to_string),
        example,
        methods,
        adds_up: ["scripts.before", "scripts.after", "scripts.onError"].contains(&key.as_str()),
        sensitive: SENSITIVE.contains(&key.as_str()),
        key,
        path,
    }
}

fn at<'a>(root: &'a Value, path: &[String]) -> Option<&'a Value> {
    let mut v = root;
    for (i, p) in path.iter().enumerate() {
        // `"auth": "none"` is `{"method": "none"}`.
        if i > 0 && path[i - 1] == "auth" && p == "method" && v.is_string() {
            return Some(v);
        }
        v = v.get(p)?;
    }
    (!v.is_null()).then_some(v)
}

/// `value` as it may leave this process, and whether something was held back.
fn shown(s: &Setting, value: &Value) -> (Value, bool) {
    let template = |t: &str| {
        let t = t.trim();
        t.is_empty() || (t.starts_with("{{") && t.ends_with("}}") && t.matches("{{").count() == 1)
    };
    if s.key == "variables.secrets" {
        let names: Map<String, Value> = value
            .as_object()
            .into_iter()
            .flatten()
            .map(|(k, _)| (k.clone(), Value::Null))
            .collect();
        return (Value::Object(names), true);
    }
    if s.key == "sync.sources" {
        let list = value.as_array().into_iter().flatten();
        return (
            list.map(|x| json!({"name": x["name"], "from": x["from"]}))
                .collect(),
            false,
        );
    }
    if s.key == "profiles" {
        let names = value.as_object().into_iter().flatten();
        return (names.map(|(k, _)| json!(k)).collect(), false);
    }
    if !s.sensitive {
        return (value.clone(), false);
    }
    match value {
        Value::Object(o) if s.kind == Kind::Map => {
            let mut hidden = false;
            let o = o
                .iter()
                .map(|(k, v)| match v {
                    Value::String(t) if !template(t) => {
                        hidden = true;
                        (k.clone(), Value::Null)
                    }
                    v => (k.clone(), v.clone()),
                })
                .collect();
            (Value::Object(o), hidden)
        }
        Value::String(t) => {
            // `user:password`: the password is what counts.
            let part = t.split_once(':').map_or(t.as_str(), |(_, p)| p);
            if template(if s.key == "http.user" { part } else { t }) {
                (value.clone(), false)
            } else {
                (Value::Null, true)
            }
        }
        _ => (value.clone(), false),
    }
}

/// The settings of the project at `root` as the pages show them.
pub fn report(root: &Path, profile: Option<&str>) -> Result<Value> {
    let mut lv = levels::levels(root);
    let (merged, _) = levels::merged_settings(&lv);
    lv.reverse();
    if lv.is_empty() {
        bail!(
            "{} has no .hurl/ folder: `hurl-tools init` creates one",
            root.display()
        );
    }
    let mut names: Vec<String> = merged["profiles"]
        .as_object()
        .map(|o| o.keys().cloned().collect())
        .unwrap_or_default();
    names.sort();
    if let Some(p) = profile {
        if !names.iter().any(|n| n == p) {
            bail!("Profile '{p}' not found");
        }
    }
    // The selected profile first, as in a run; the others last, for what they would set.
    names.sort_by_key(|n| Some(n.as_str()) != profile);

    let files: Vec<(Value, String, bool)> = lv
        .iter()
        .map(|l| {
            let text = std::fs::read_to_string(l.settings_path()).unwrap_or_default();
            let broken = !text.trim().is_empty()
                && !hurl_runner::jsonc::parse(&text).is_ok_and(|v| v.is_object());
            (l.settings(), text, broken)
        })
        .collect();
    let level = |i: usize| Layer {
        level: i,
        dir: lv[i].dir.clone(),
        file: lv[i].settings_path(),
        profile: None,
        active: true,
        value: files[i].0.clone(),
        pointer: String::new(),
    };
    let in_profile = |name: &str| -> Vec<Layer> {
        (0..lv.len())
            .filter(|i| *i == 0 || files[*i].0["profiles"].get(name).is_some())
            .map(|i| Layer {
                profile: Some(name.to_string()),
                active: Some(name) == profile,
                value: files[i].0["profiles"][name].clone(),
                pointer: format!("/profiles/{}", escape_pointer(name)),
                ..level(i)
            })
            .collect()
    };
    let mut layers: Vec<Layer> = Vec::new();
    for n in names.iter().filter(|n| Some(n.as_str()) == profile) {
        layers.extend(in_profile(n));
    }
    layers.extend((0..lv.len()).map(level));
    for n in names.iter().filter(|n| Some(n.as_str()) != profile) {
        layers.extend(in_profile(n));
    }

    // What a run uses: the levels merged, then the profile over them.
    let mut effective = merged.clone();
    if let Some(p) = profile {
        let p = &merged["profiles"][p];
        for (key, name) in IN_PROFILE {
            if let (Some(v), Some((a, b))) = (p.get(*name), key.split_once('.')) {
                if effective[a].is_null() {
                    effective[a] = json!({});
                }
                if !v.is_null() && effective[a].is_object() {
                    effective[a][b] = v.clone();
                }
            }
        }
        if let Some(a) = p.get("auth") {
            hurl_runner::auth::overlay(&mut effective["auth"], a);
        }
        if let Some(m) = p.get("mcp").filter(|m| m.is_object()) {
            if !effective["mcp"].is_object() {
                effective["mcp"] = json!({});
            }
            levels::merge(&mut effective["mcp"], m.clone());
        }
    }

    let spans: Vec<Spans> = files.iter().map(|(_, t, _)| Spans::of(t)).collect();
    let auth = |name: &str| at(&effective, &dotted(&["auth", name])).and_then(Value::as_str);
    let method = auth("method").unwrap_or_default();
    let with_flow = format!("{method} {}", auth("flow").unwrap_or("clientCredentials"));
    let mut rows = Vec::new();
    for s in catalog() {
        let mut set = Vec::new();
        let mut from: Option<usize> = None;
        // Whether `inherit` holds is up to each level itself.
        let value = if s.key == "inherit" {
            at(&files[0].0, &s.path)
        } else {
            at(&effective, &s.path)
        };
        for (i, layer) in layers.iter().enumerate() {
            let path = match (&layer.profile, &s.profile_path) {
                (None, _) => &s.path,
                (Some(_), Some(p)) => p,
                (Some(_), None) => continue,
            };
            let Some(v) = at(&layer.value, path) else {
                continue;
            };
            let pointer: String = path
                .iter()
                .map(|p| format!("/{}", escape_pointer(p)))
                .collect();
            let spans = &spans[layer.level];
            let line = spans
                .key(&format!("{}{pointer}", layer.pointer))
                .or_else(|| spans.key(&format!("{}/{}", layer.pointer, path[0])))
                .map_or(0, |(at, _)| {
                    crate::check::position(&files[layer.level].1, at).0
                });
            if from.is_none() && layer.active && value.is_some() {
                from = Some(i);
            }
            let (v, hidden) = shown(&s, v);
            let mut entry = json!({"layer": i, "value": v, "line": line});
            if hidden {
                entry["hidden"] = json!(true);
            }
            set.push(entry);
        }
        let mut row = serde_json::to_value(&s)?;
        if let Some(v) = value.filter(|_| from.is_some()) {
            let (v, hidden) = shown(&s, v);
            row["value"] = v;
            row["from"] = json!(from);
            if hidden {
                row["hidden"] = json!(true);
            }
        }
        row["set"] = Value::Array(set);
        // Auth settings of other methods do nothing now.
        if !s.methods.is_empty() {
            let used = s.methods.iter().any(|m| m == method || *m == with_flow);
            row["unused"] = json!(!used);
        }
        rows.push(row);
    }
    let sections: Vec<Value> = SECTIONS
        .iter()
        .map(|(id, title, _)| json!({"id": id, "title": title}))
        .collect();
    let broken: Vec<&PathBuf> = layers
        .iter()
        .filter(|l| l.profile.is_none() && files[l.level].2)
        .map(|l| &l.file)
        .collect();
    let mut profiles = names;
    profiles.sort();
    Ok(json!({
        "version": 1,
        "root": lv[0].dir,
        "profile": profile,
        "profiles": profiles,
        "layers": layers,
        "broken": broken,
        "sections": sections,
        "settings": rows,
    }))
}

fn plain(v: &Value) -> String {
    match v {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        v => v.to_string(),
    }
}

/// Prints the settings: the ones that are set, or with `filter` every one it names, with
/// what it does.
pub fn run(
    filter: Option<String>,
    all: bool,
    schema: bool,
    json: bool,
    root: Option<PathBuf>,
    profile: Option<String>,
) -> Result<()> {
    if schema {
        print!("{SCHEMA}");
        return Ok(());
    }
    let root = match root {
        Some(r) => std::path::absolute(r)?,
        None => std::env::current_dir()?,
    };
    let report = report(&root, profile.as_deref().filter(|p| !p.is_empty()))?;
    if json {
        println!("{}", serde_json::to_string_pretty(&report)?);
        return Ok(());
    }
    let project = PathBuf::from(plain(&report["root"]));
    let wanted = filter.as_deref().map(str::to_lowercase);
    let mut printed = 0;
    for s in report["settings"].as_array().into_iter().flatten() {
        let key = plain(&s["key"]);
        match &wanted {
            Some(w) if !key.to_lowercase().contains(w) => continue,
            None if !all && s["from"].is_null() => continue,
            _ => {}
        }
        printed += 1;
        let source = match s["from"].as_u64() {
            Some(i) => {
                let l = &report["layers"][i as usize];
                let file = levels::shown_from(Path::new(&plain(&l["file"])), &project);
                match l["profile"].as_str() {
                    Some(p) => format!("{file}, profile {p}"),
                    None => file,
                }
            }
            None => "default".into(),
        };
        let value = if s["from"].is_null() {
            &s["default"]
        } else {
            &s["value"]
        };
        let value = if s["hidden"] == true && value.is_null() {
            "(hidden)".into()
        } else if value.is_null() {
            "(not set)".into()
        } else {
            value.to_string()
        };
        println!("{key} = {value}  ({source})");
        if wanted.is_some() {
            println!("    {}", plain(&s["description"]));
            if let Some(c) = s["enum"].as_array() {
                let c: Vec<String> = c.iter().map(plain).collect();
                println!("    One of: {}", c.join(", "));
            }
        }
    }
    if printed == 0 {
        match filter {
            Some(f) => bail!("no setting matches \"{f}\""),
            None => {
                println!("Every setting has its default. `hurl-tools settings --all` lists them.")
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(root: &Path, file: &str, text: &str) {
        let p = root.join(file);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }
    fn row<'a>(r: &'a Value, key: &str) -> &'a Value {
        r["settings"]
            .as_array()
            .unwrap()
            .iter()
            .find(|s| s["key"] == key)
            .unwrap_or_else(|| panic!("no {key}"))
    }

    #[test]
    fn every_setting_of_the_schema_has_a_row_in_a_known_place() {
        let schema: Value = serde_json::from_str(SCHEMA).unwrap();
        for name in schema["properties"].as_object().unwrap().keys() {
            assert!(
                name == "$schema" || SECTIONS.iter().any(|(s, ..)| s == name),
                "settings.rs has no section for {name}"
            );
        }
        let all = catalog();
        for (section, _, groups) in SECTIONS {
            for (group, keys) in *groups {
                for k in *keys {
                    assert!(
                        all.iter().any(|s| s.key == format!("{section}.{k}")),
                        "{section}.{k} in group {group:?} is not in the schema"
                    );
                }
            }
            // A section with named groups names every key, so none lands under no heading.
            if groups.iter().any(|(g, _)| !g.is_empty()) {
                let left: Vec<_> = all
                    .iter()
                    .filter(|s| s.section == *section && s.group.is_empty())
                    .map(|s| &s.key)
                    .collect();
                assert!(left.is_empty(), "give {left:?} a group in settings.rs");
            }
        }
        for s in &all {
            assert!(!s.description.is_empty(), "{} has no description", s.key);
        }
        for k in SENSITIVE {
            assert!(all.iter().any(|s| s.key == *k), "{k} is not a setting");
        }
    }

    #[test]
    fn the_nearest_level_wins_and_the_profile_wins_over_all() {
        let dir = tempfile::tempdir().unwrap();
        let ws = dir.path();
        std::fs::create_dir(ws.join(".git")).unwrap();
        write(ws, ".hurl/settings.json", "// shared\n{\n  \"http\": { \"maxTime\": 30, \"insecure\": true },\n  \"run\": { \"retry\": 1 },\n  \"scripts\": { \"before\": [\"a.js\"] }\n}");
        write(ws, "p/.hurl/settings.json", "{\n  // own\n  \"http\": {\n    \"maxTime\": 5\n  },\n  \"scripts\": { \"before\": [\"b.js\"] },\n  \"profiles\": { \"dev\": { \"retry\": 9, \"insecure\": false, \"mcp\": { \"mutating\": \"allow\" } } }\n}");
        let p = ws.join("p");
        let r = report(&p, None).unwrap();
        let t = row(&r, "http.maxTime");
        assert_eq!(t["value"], 5);
        assert_eq!(
            r["layers"][t["from"].as_u64().unwrap() as usize]["level"],
            0
        );
        assert_eq!(t["set"][0]["line"], 3, "comments do not shift lines");
        assert_eq!(t["set"][1]["value"], 30);
        assert_eq!(row(&r, "scripts.before")["value"], json!(["a.js", "b.js"]));
        assert_eq!(row(&r, "run.retry")["value"], 1);
        assert_eq!(row(&r, "run.retry")["set"].as_array().unwrap().len(), 2);
        assert!(row(&r, "http.location")["value"].is_null());
        assert_eq!(row(&r, "http.location")["default"], false);

        let r = report(&p, Some("dev")).unwrap();
        assert_eq!(row(&r, "run.retry")["value"], 9);
        assert_eq!(row(&r, "http.insecure")["value"], false);
        assert_eq!(row(&r, "mcp.mutating")["value"], "allow");
        let from = row(&r, "http.insecure")["from"].as_u64().unwrap() as usize;
        assert_eq!(r["layers"][from]["profile"], "dev");
        assert!(report(&p, Some("nope")).is_err());
    }

    #[test]
    fn secrets_written_in_the_file_never_leave_it() {
        let dir = tempfile::tempdir().unwrap();
        write(
            dir.path(),
            ".hurl/settings.json",
            r#"{"http":{"user":"me:LEAK"},"variables":{"secrets":{"k":"LEAK"}},
               "auth":{"method":"oauth2","clientId":"id","clientSecret":"LEAK","password":{"secret":"pw"},"tokenParams":{"a":"LEAK","b":"{{b}}"}},
               "sync":{"sources":[{"name":"x","from":"x.json","headers":{"Authorization":"LEAK"}}]},
               "profiles":{"dev":{"auth":{"method":"bearer","token":"LEAK"}},"t":{"auth":{"method":"bearer","token":"{{t}}"}}}}"#,
        );
        let r = report(dir.path(), None).unwrap();
        assert!(!r.to_string().contains("LEAK"), "{r:#}");
        assert_eq!(row(&r, "auth.clientSecret")["hidden"], true);
        assert_eq!(row(&r, "auth.password")["value"], json!({"secret": "pw"}));
        assert_eq!(row(&r, "auth.clientId")["value"], "id");
        assert_eq!(row(&r, "auth.clientId")["unused"], false);
        assert_eq!(row(&r, "auth.token")["unused"], true);
        assert_eq!(row(&r, "auth.password")["unused"], true, "another flow");
        assert_eq!(
            row(&r, "auth.password")["description"],
            "Password (use a secret)"
        );
        // Another method in the profile replaces the block.
        let r = report(dir.path(), Some("t")).unwrap();
        assert_eq!(row(&r, "auth.token")["value"], "{{t}}");
        assert!(row(&r, "auth.clientId")["value"].is_null());
    }

    #[test]
    fn auth_none_and_broken_files_are_shown_as_they_are() {
        let dir = tempfile::tempdir().unwrap();
        write(dir.path(), ".hurl/settings.json", r#"{"auth":"none"}"#);
        let r = report(dir.path(), None).unwrap();
        assert_eq!(row(&r, "auth.method")["value"], "none");
        write(dir.path(), ".hurl/settings.json", r#"{"auth": "#);
        let r = report(dir.path(), None).unwrap();
        assert_eq!(r["broken"].as_array().unwrap().len(), 1);
    }
}
