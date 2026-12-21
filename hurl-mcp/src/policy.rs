//! What an agent may do in a project: which hosts its runs reach, whether requests that
//! change data run, and how much of a response it sees. Set in `.hurl/settings.json`
//! under `"mcp"` (and per profile under `profiles.<name>.mcp`); strict by default.

use crate::project::Project;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::net::IpAddr;

/// Methods that never change data. Every other method needs the project's consent.
pub const SAFE_METHODS: &[&str] = &["GET", "HEAD", "OPTIONS"];

/// Methods a hook may not turn a request into when a run was not approved.
pub const MUTATING_METHODS: &str = "POST,PUT,PATCH,DELETE,TRACE,CONNECT,PROPFIND,PROPPATCH,MKCOL,COPY,MOVE,LOCK,UNLOCK,PURGE,LINK,UNLINK";

/// Whether a .hurl line starts a request: an upper-case method, a space, then a URL.
pub fn starts_with_method(line: &str) -> bool {
    match line.split_once(' ') {
        Some((m, rest)) => {
            m != "HTTP"
                && m.len() >= 3
                && m.bytes().all(|b| b.is_ascii_uppercase())
                && !rest.trim().is_empty()
        }
        None => false,
    }
}

pub fn is_mutating(method: &str) -> bool {
    !SAFE_METHODS.contains(&method.to_ascii_uppercase().as_str())
}

/// What happens to a request that changes data.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mutating {
    /// Ask the person (MCP elicitation) before it is sent.
    Confirm,
    /// Send it.
    Allow,
    /// Never send it.
    Deny,
}

impl Mutating {
    fn parse(v: &Value) -> Self {
        match v.as_str() {
            Some("allow") => Self::Allow,
            Some("deny") => Self::Deny,
            _ => Self::Confirm,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Confirm => "confirm",
            Self::Allow => "allow",
            Self::Deny => "deny",
        }
    }
}

/// One allowed host: a name (or `*.suffix`) and an optional port.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostRule {
    pub host: String,
    pub port: Option<u16>,
}

impl HostRule {
    pub fn matches(&self, host: &str, port: u16) -> bool {
        if self.port.is_some_and(|p| p != port) {
            return false;
        }
        if self.host == "*" {
            return true;
        }
        match self.host.strip_prefix("*.") {
            Some(suffix) => host.len() > suffix.len() && host.ends_with(&format!(".{suffix}")),
            None => self.host == host,
        }
    }
    fn display(&self) -> String {
        match self.port {
            Some(p) => format!("{}:{p}", self.host),
            None => self.host.clone(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct Policy {
    pub hosts: Vec<HostRule>,
    /// `"*"` in `mcp.hosts`: any host (cloud metadata addresses stay blocked).
    pub any_host: bool,
    pub mutating: Mutating,
    pub scripts: bool,
    pub max_body_bytes: usize,
    pub timeout_secs: u64,
    /// Where connections go: the project's `http.proxy`, else the proxy environment
    /// variables of the server (VS Code passes its own `http.proxy` there), else direct.
    pub fallback: Fallback,
    /// Endpoints the project's own auth posts to (token, device code). A run that was
    /// not approved to change data may still POST there, so sign-in keeps working.
    pub auth_endpoints: Vec<Endpoint>,
    /// Settings that can't be used (a bad proxy URL...): runs are refused until fixed.
    pub errors: Vec<String>,
}

/// How a connection leaves the gate.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Via {
    Direct,
    Proxy(Upstream),
}

impl Via {
    pub fn display(&self) -> String {
        match self {
            Self::Direct => "direct".into(),
            Self::Proxy(u) => format!("proxy {}", u.display()),
        }
    }
}

/// How the gate speaks to an upstream proxy.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProxyKind {
    /// `http://`: CONNECT for https, absolute-form requests for http.
    #[default]
    Http,
    /// `https://`: the same over TLS to the proxy, checked against the system's CAs.
    Https,
    /// `socks5://` and `socks5h://`: the proxy opens every connection (it resolves the
    /// name either way, as the host check already happened here).
    Socks5,
}

/// An upstream (corporate) proxy the gate chains to.
#[derive(Clone, PartialEq, Eq)]
pub struct Upstream {
    pub kind: ProxyKind,
    pub host: String,
    pub port: u16,
    /// The `Proxy-Authorization` value, from `user:password@` in the proxy URL.
    pub authorization: Option<String>,
    /// Extra lines for the proxy only (`http.proxyHeaders`), such as a token header.
    pub headers: Vec<String>,
    /// `user:password@` of a SOCKS5 proxy (RFC 1929), decoded.
    pub socks_credentials: Option<(String, String)>,
}

impl std::fmt::Debug for Upstream {
    // Credentials never reach a log.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Upstream({})", self.display())
    }
}

impl Upstream {
    /// `host:port`, never the credentials.
    pub fn display(&self) -> String {
        let scheme = match self.kind {
            ProxyKind::Http => "",
            ProxyKind::Https => "https://",
            ProxyKind::Socks5 => "socks5://",
        };
        if self.host.contains(':') {
            format!("{scheme}[{}]:{}", self.host, self.port)
        } else {
            format!("{scheme}{}:{}", self.host, self.port)
        }
    }
}

/// Where the gate sends connections.
#[derive(Debug, Clone)]
pub struct Fallback {
    /// For `http://` requests.
    pub http: Via,
    /// For `https://` (CONNECT) requests.
    pub https: Via,
    /// Hosts that go direct anyway (`http.noproxy`, `NO_PROXY`), curl's rules.
    pub no_proxy: Vec<String>,
    /// Where the fallback came from, for the summary.
    pub source: &'static str,
}

impl Default for Fallback {
    fn default() -> Self {
        Self {
            http: Via::Direct,
            https: Via::Direct,
            no_proxy: Vec::new(),
            source: "none",
        }
    }
}

/// A URL a request may POST to without approval: host, port and path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Endpoint {
    pub host: String,
    pub port: u16,
    pub path: String,
}

/// Bodies longer than this are cut in results unless the project says otherwise.
pub const DEFAULT_MAX_BODY: usize = 64 * 1024;
pub const DEFAULT_TIMEOUT_SECS: u64 = 120;

const LOCAL_HOSTS: &[&str] = &["localhost", "127.0.0.1", "::1"];

impl Policy {
    pub fn load(project: &Project, profile: Option<&str>) -> Self {
        let mcp = project.mcp_settings(profile);
        let mut hosts = Vec::new();
        let mut any_host = false;
        match mcp["hosts"].as_array() {
            Some(list) => {
                for item in list.iter().filter_map(Value::as_str) {
                    let item = item.trim();
                    if item == "*" {
                        any_host = true;
                    } else if item.contains("{{") {
                        // `{{name}}`: the hosts that variable has in any profile or env file.
                        let name = item.trim_start_matches("{{").trim_end_matches("}}").trim();
                        for value in all_values(project, name) {
                            hosts.extend(url_host(&value));
                        }
                    } else if let Some(rule) = parse_rule(item) {
                        hosts.push(rule);
                    }
                }
            }
            None => {
                // Default: localhost, and every host a URL-valued variable points at.
                hosts.extend(LOCAL_HOSTS.iter().map(|h| HostRule {
                    host: h.to_string(),
                    port: None,
                }));
                let mut profiles: Vec<Option<String>> = vec![None];
                profiles.extend(project.profiles().into_iter().map(Some));
                for p in profiles {
                    for defs in project.variables(p.as_deref()).values() {
                        for d in defs {
                            // A new project's placeholder profiles (staging.example.com)
                            // name hosts nobody chose: reserved names are never a default.
                            hosts.extend(url_host(&d.value).filter(|r| !is_reserved_host(&r.host)));
                        }
                    }
                }
            }
        }
        // The project's own auth endpoints and API description downloads are configured
        // by the person, so agent runs (which go through the gate) may reach them.
        let mut errors = Vec::new();
        let auth_endpoints = auth_endpoints(project, profile);
        for e in &auth_endpoints {
            hosts.push(HostRule {
                host: e.host.clone(),
                port: Some(e.port),
            });
        }
        for url in sync_urls(project) {
            hosts.extend(url_host(&url));
        }
        hosts.sort_by_key(HostRule::display);
        hosts.dedup();
        let vars = template_values(project, profile);
        let http = project_http(project);
        let fallback = match &http.proxy {
            Some(p) => match parse_proxy(p, &vars, &http.headers) {
                Ok(via) => Fallback {
                    http: via.clone(),
                    https: via,
                    no_proxy: split_no_proxy(http.noproxy.as_deref().unwrap_or("")),
                    source: "http.proxy",
                },
                Err(e) => {
                    errors.push(format!("http.proxy: {e}"));
                    Fallback::default()
                }
            },
            None => env_fallback(&mut errors),
        };
        Self {
            hosts,
            any_host,
            fallback,
            auth_endpoints,
            errors,
            mutating: Mutating::parse(&mcp["mutating"]),
            scripts: mcp["scripts"].as_bool().unwrap_or(true),
            max_body_bytes: mcp["maxBodyBytes"]
                .as_u64()
                .map(|n| n as usize)
                .unwrap_or(DEFAULT_MAX_BODY),
            timeout_secs: mcp["timeoutSeconds"]
                .as_u64()
                .filter(|n| *n > 0)
                .unwrap_or(DEFAULT_TIMEOUT_SECS),
        }
    }

    /// Whether a run may connect to `host:port` (the name as the request gave it).
    pub fn allows_host(&self, host: &str, port: u16) -> bool {
        let host = normalize_host(host);
        self.any_host || self.hosts.iter().any(|r| r.matches(&host, port))
    }

    /// How a connection to `host` leaves the gate, as curl would send it outside the
    /// gate. Loopback always goes direct: no proxy can reach this machine's own ports.
    pub fn route_for(&self, host: &str, tls: bool) -> &Via {
        static DIRECT: Via = Via::Direct;
        let host = normalize_host(host);
        if is_loopback(&host) || no_proxy_matches(&self.fallback.no_proxy, &host) {
            return &DIRECT;
        }
        if tls {
            &self.fallback.https
        } else {
            &self.fallback.http
        }
    }

    /// Whether `host:port` + `path` is one of the project's auth endpoints.
    pub fn is_auth_endpoint(&self, host: &str, port: u16, path: &str) -> bool {
        let host = normalize_host(host);
        self.auth_endpoints.iter().any(|e| {
            e.host == host
                && e.port == port
                && e.path.trim_end_matches('/') == path.trim_end_matches('/')
        })
    }

    pub fn summary(&self) -> Value {
        let mut out = json!({
            "hosts": if self.any_host { vec!["*".to_string()] } else { self.hosts.iter().map(HostRule::display).collect() },
            "mutating": self.mutating.as_str(),
            "scripts": self.scripts,
            "maxBodyBytes": self.max_body_bytes,
        });
        if self.fallback.http != Via::Direct || self.fallback.https != Via::Direct {
            let mut f = json!({"from": self.fallback.source});
            if self.fallback.http == self.fallback.https {
                f["via"] = json!(self.fallback.https.display());
            } else {
                f["http"] = json!(self.fallback.http.display());
                f["https"] = json!(self.fallback.https.display());
            }
            // Machine-wide NO_PROXY lists run long; the count is enough for an agent, and
            // the dry run shows each request's own route.
            if !self.fallback.no_proxy.is_empty() {
                f["noProxyEntries"] = json!(self.fallback.no_proxy.len());
            }
            out["upstreamProxy"] = f;
        }
        if !self.errors.is_empty() {
            out["errors"] = json!(self.errors);
        }
        out
    }
}

/// Every value variable `name` has, in any profile or env file.
fn all_values(project: &Project, name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut profiles: Vec<Option<String>> = vec![None];
    profiles.extend(project.profiles().into_iter().map(Some));
    for p in profiles {
        if let Some(defs) = project.variables(p.as_deref()).get(name) {
            out.extend(defs.iter().map(|d| d.value.clone()));
        }
    }
    out
}

/// The host of an `http(s)://` URL, as a rule for any port.
fn url_host(value: &str) -> Option<HostRule> {
    let v = value.trim().trim_matches('"');
    if !(v.starts_with("http://") || v.starts_with("https://")) {
        return None;
    }
    let url = url::Url::parse(v).ok()?;
    let host = normalize_host(url.host_str()?);
    if host.contains("{{") || host.is_empty() {
        return None;
    }
    Some(HostRule { host, port: None })
}

/// Names reserved for documentation and tests (RFC 2606, RFC 6761): `example.com`,
/// `example.org`, `example.net` and their subdomains, and the `.example`, `.test` and
/// `.invalid` top-level domains. They are placeholders, never a real API.
fn is_reserved_host(host: &str) -> bool {
    let host = host.trim_end_matches('.');
    ["example.com", "example.org", "example.net"]
        .iter()
        .any(|d| host == *d || host.ends_with(&format!(".{d}")))
        || ["example", "test", "invalid"]
            .iter()
            .any(|tld| host == *tld || host.ends_with(&format!(".{tld}")))
}

/// `host`, `host:port`, `*.example.com`, `[::1]:8080` or a URL.
fn parse_rule(item: &str) -> Option<HostRule> {
    if item.contains("://") {
        let url = url::Url::parse(item).ok()?;
        return Some(HostRule {
            host: normalize_host(url.host_str()?),
            port: url.port(),
        });
    }
    if let Some(rest) = item.strip_prefix('[') {
        let (h, tail) = rest.split_once(']')?;
        let port = tail.strip_prefix(':').and_then(|p| p.parse().ok());
        return Some(HostRule {
            host: normalize_host(h),
            port,
        });
    }
    match item.rsplit_once(':') {
        // `host:*`: any port.
        Some((h, "*")) if !h.contains(':') => Some(HostRule {
            host: normalize_host(h),
            port: None,
        }),
        Some((h, p)) if !h.contains(':') && p.chars().all(|c| c.is_ascii_digit()) => {
            Some(HostRule {
                host: normalize_host(h),
                port: p.parse().ok(),
            })
        }
        _ => Some(HostRule {
            host: normalize_host(item),
            port: None,
        }),
    }
}

/// The project's `http` settings that matter for routing (profiles don't set `http`; the
/// runner reads it from the settings only).
struct ProjectHttp {
    proxy: Option<String>,
    noproxy: Option<String>,
    headers: Vec<String>,
}

fn project_http(project: &Project) -> ProjectHttp {
    let http = &project.settings["http"];
    let headers = http
        .get("proxyHeaders")
        .or_else(|| http.get("proxy_headers"))
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    ProjectHttp {
        proxy: http["proxy"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string),
        noproxy: http["noproxy"].as_str().map(str::to_string),
        headers,
    }
}

/// Proxy environment variables of the server process (the runner never sees them: they
/// would send requests around the gate), with curl's names and precedence.
fn env_fallback(errors: &mut Vec<String>) -> Fallback {
    let get = |names: &[&str]| {
        names
            .iter()
            .find_map(|n| std::env::var(n).ok().filter(|v| !v.trim().is_empty()))
    };
    let all = get(&["ALL_PROXY", "all_proxy"]);
    let http = get(&["http_proxy"]).or_else(|| all.clone());
    let https = get(&["HTTPS_PROXY", "https_proxy"]).or_else(|| all.clone());
    if http.is_none() && https.is_none() {
        return Fallback::default();
    }
    let none = BTreeMap::new();
    let mut parse = |name: &str, v: Option<String>| match v {
        None => Via::Direct,
        Some(v) => match parse_proxy(&v, &none, &[]) {
            Ok(via) => via,
            Err(e) => {
                errors.push(format!("{name} in the environment: {e}"));
                Via::Direct
            }
        },
    };
    Fallback {
        http: parse("http_proxy", http),
        https: parse("HTTPS_PROXY", https),
        no_proxy: split_no_proxy(&get(&["NO_PROXY", "no_proxy"]).unwrap_or_default()),
        source: "environment",
    }
}

/// `http://[user:password@]host[:port]`, `host:port`, or `direct`. `{{name}}` takes the
/// variable's value (so a password can stay in `.env.local` or a secret).
fn parse_proxy(
    value: &str,
    vars: &BTreeMap<String, String>,
    headers: &[String],
) -> Result<Via, String> {
    let value = value.trim();
    if matches!(value, "direct" | "none" | "DIRECT") {
        return Ok(Via::Direct);
    }
    let expanded = expand(value, vars, true)?;
    let with_scheme = if expanded.contains("://") {
        expanded
    } else {
        format!("http://{expanded}")
    };
    let url = url::Url::parse(&with_scheme)
        .map_err(|_| format!("{} is not a proxy URL", redact_userinfo(value)))?;
    let kind = match url.scheme() {
        "http" => ProxyKind::Http,
        "https" => ProxyKind::Https,
        "socks5" | "socks5h" => ProxyKind::Socks5,
        other => {
            return Err(format!(
                "{other}:// proxies aren't supported for agent runs; use the proxy's http://, https:// or socks5:// address"
            ))
        }
    };
    let host = normalize_host(
        url.host_str()
            .ok_or_else(|| format!("{} has no host", redact_userinfo(value)))?,
    );
    let credentials = (!url.username().is_empty()).then(|| {
        (
            percent_decode(url.username()),
            percent_decode(url.password().unwrap_or("")),
        )
    });
    // curl's default ports: 1080 for http and socks proxies, 443 for https ones.
    let default_port = if kind == ProxyKind::Https { 443 } else { 1080 };
    let (authorization, socks_credentials) = match kind {
        ProxyKind::Socks5 => (None, credentials),
        _ => (
            credentials.map(|(u, p)| format!("Basic {}", base64(format!("{u}:{p}").as_bytes()))),
            None,
        ),
    };
    Ok(Via::Proxy(Upstream {
        kind,
        host,
        port: url.port().unwrap_or(default_port).max(1),
        authorization,
        headers: headers.to_vec(),
        socks_credentials,
    }))
}

/// `{{name}}` replaced by the variable's value; an unknown name is an error.
/// With `encode` (a proxy URL), characters that would change the URL's shape are
/// percent-encoded.
fn expand(value: &str, vars: &BTreeMap<String, String>, encode: bool) -> Result<String, String> {
    let mut out = String::new();
    let mut rest = value;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let end = rest[start..]
            .find("}}")
            .ok_or_else(|| "unclosed {{ in the proxy URL".to_string())?;
        let name = rest[start + 2..start + end].trim();
        let v = vars
            .get(name)
            .cloned()
            .or_else(|| std::env::var(format!("HURL_SECRET_{name}")).ok())
            .ok_or_else(|| format!("the proxy URL uses {{{{{name}}}}}, which has no value"))?;
        // A value can't change the URL's shape: `@`, `/`, `?`, `#` in a password stay
        // part of the password instead of naming another host.
        if !encode {
            out.push_str(&v);
            rest = &rest[start + end + 2..];
            continue;
        }
        for c in v.chars() {
            match c {
                '@' | '/' | '?' | '#' | '%' | ' ' | '\r' | '\n' | '\\' => {
                    let mut b = [0u8; 4];
                    for byte in c.encode_utf8(&mut b).bytes() {
                        out.push_str(&format!("%{byte:02X}"));
                    }
                }
                c => out.push(c),
            }
        }
        rest = &rest[start + end + 2..];
    }
    out.push_str(rest);
    Ok(out)
}

/// The winning value of every variable for `profile`.
fn template_values(project: &Project, profile: Option<&str>) -> BTreeMap<String, String> {
    project
        .variables(profile)
        .into_iter()
        .filter_map(|(k, defs)| {
            defs.last()
                .map(|d| (k, d.value.trim().trim_matches('"').to_string()))
        })
        .collect()
}

/// The token and device-code URLs of the project's auth, in the settings and every
/// profile, with variables filled in.
fn auth_endpoints(project: &Project, profile: Option<&str>) -> Vec<Endpoint> {
    let mut blocks: Vec<(&Value, Option<&str>)> = vec![(&project.settings["auth"], profile)];
    let profiles = project.profiles();
    for p in &profiles {
        blocks.push((
            &project.settings["profiles"][p.as_str()]["auth"],
            Some(p.as_str()),
        ));
    }
    let mut out = Vec::new();
    for (auth, p) in blocks {
        let vars = template_values(project, p);
        // One method, or named methods (`{"default": {...}, "admin": {...}}`).
        let mut methods = vec![auth];
        if let Some(o) = auth.as_object() {
            methods.extend(o.values().filter(|v| v.is_object()));
        }
        for m in methods {
            for key in [
                "tokenUrl",
                "token_url",
                "deviceAuthorizationUrl",
                "device_authorization_url",
            ] {
                let Some(raw) = m[key].as_str() else { continue };
                let Ok(v) = expand(raw, &vars, false) else {
                    continue;
                };
                let Ok(url) = url::Url::parse(v.trim()) else {
                    continue;
                };
                let (Some(host), Some(port)) = (url.host_str(), url.port_or_known_default()) else {
                    continue;
                };
                let e = Endpoint {
                    host: normalize_host(host),
                    port,
                    path: url.path().to_string(),
                };
                if !out.contains(&e) {
                    out.push(e);
                }
            }
        }
    }
    out
}

/// The URLs of the project's saved API description sources (`sync.sources[].from`).
fn sync_urls(project: &Project) -> Vec<String> {
    project.settings["sync"]["sources"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s["from"].as_str())
        .filter(|f| f.starts_with("http://") || f.starts_with("https://"))
        .map(str::to_string)
        .collect()
}

fn split_no_proxy(v: &str) -> Vec<String> {
    v.split([',', ' '])
        .map(|s| s.trim().to_ascii_lowercase())
        .filter(|s| !s.is_empty())
        .collect()
}

/// curl's `NO_PROXY` rules: `*` for everything, a name matches itself and its
/// subdomains (a leading `.` or `*.` is optional), an address matches itself or a
/// CIDR range (`10.0.0.0/8`).
fn no_proxy_matches(list: &[String], host: &str) -> bool {
    let ip = host.parse::<IpAddr>().ok().map(|i| i.to_canonical());
    list.iter().any(|entry| {
        if let (Some(ip), Some((net, bits))) = (ip, entry.split_once('/')) {
            return in_cidr(ip, net, bits);
        }
        // `host:port` (but not a bare IPv6 address).
        let e = match entry.rsplit_once(':') {
            Some((h, p)) if !h.contains(':') && p.chars().all(|c| c.is_ascii_digit()) => h,
            _ => entry.as_str(),
        };
        let e = normalize_host(e.trim_start_matches("*.").trim_start_matches('.'));
        e == "*" || host == e || host.ends_with(&format!(".{e}"))
    })
}

fn in_cidr(ip: IpAddr, net: &str, bits: &str) -> bool {
    let (Ok(net), Ok(bits)) = (net.parse::<IpAddr>(), bits.parse::<u32>()) else {
        return false;
    };
    match (ip, net.to_canonical()) {
        (IpAddr::V4(a), IpAddr::V4(n)) if bits <= 32 => {
            let mask = if bits == 0 {
                0
            } else {
                u32::MAX << (32 - bits)
            };
            u32::from(a) & mask == u32::from(n) & mask
        }
        (IpAddr::V6(a), IpAddr::V6(n)) if bits <= 128 => {
            let mask = if bits == 0 {
                0
            } else {
                u128::MAX << (128 - bits)
            };
            u128::from(a) & mask == u128::from(n) & mask
        }
        _ => false,
    }
}

fn is_loopback(host: &str) -> bool {
    host == "localhost"
        || host.ends_with(".localhost")
        || host
            .parse::<IpAddr>()
            .is_ok_and(|ip| ip.to_canonical().is_loopback())
}

fn percent_decode(s: &str) -> String {
    url::form_urlencoded::parse(format!("x={}", s.replace('+', "%2B")).as_bytes())
        .next()
        .map(|(_, v)| v.into_owned())
        .unwrap_or_default()
}

/// `user:password@` taken out, for messages.
fn redact_userinfo(v: &str) -> String {
    match (v.find("://"), v.rfind('@')) {
        (Some(s), Some(at)) if at > s => format!("{}***@{}", &v[..s + 3], &v[at + 1..]),
        (None, Some(at)) => format!("***@{}", &v[at + 1..]),
        _ => v.to_string(),
    }
}

fn base64(input: &[u8]) -> String {
    const T: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    for chunk in input.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = (b[0] as u32) << 16 | (b[1] as u32) << 8 | b[2] as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(T[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

pub fn normalize_host(h: &str) -> String {
    h.trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .trim_end_matches('.')
        .to_ascii_lowercase()
}

/// Cloud metadata and other link-local addresses, never reachable from an agent run.
pub fn is_blocked_ip(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            // 169.254.0.0/16 (link-local, AWS/GCP/Azure metadata), Alibaba's 100.100.100.200.
            (o[0] == 169 && o[1] == 254) || o == [100, 100, 100, 200]
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            // fe80::/10 link-local, AWS's fd00:ec2::254.
            (s[0] & 0xffc0) == 0xfe80 || (s[0] == 0xfd00 && s[1] == 0x0ec2)
        }
    }
}

/// Host names of metadata services, blocked whatever they resolve to.
pub fn is_blocked_name(host: &str) -> bool {
    let h = normalize_host(host);
    matches!(
        h.as_str(),
        "metadata" | "metadata.google.internal" | "instance-data"
    ) || h.ends_with(".metadata.google.internal")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn project(settings: &str, env: &str) -> (tempfile::TempDir, Project) {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir_all(dir.path().join(".hurl")).unwrap();
        fs::write(dir.path().join(".hurl/settings.json"), settings).unwrap();
        fs::write(dir.path().join(".hurl/.env"), env).unwrap();
        let p = Project::load(dir.path());
        (dir, p)
    }

    #[test]
    fn default_hosts_come_from_url_variables() {
        let (_d, p) = project(
            r#"{"profiles":{"prod":{"variables":{"host":"https://api.acme.dev"}},
                "staging":{"variables":{"host":"https://staging.example.com"}}}}"#,
            "host=http://localhost:3000\nother=https://Auth.Acme.dev./x\nname=bob\nmock=http://api.test\n",
        );
        let pol = Policy::load(&p, None);
        assert!(pol.allows_host("api.acme.dev", 443));
        assert!(pol.allows_host("auth.acme.dev", 443));
        // Placeholders from a new project's profiles are not chosen hosts.
        assert!(!pol.allows_host("staging.example.com", 443));
        assert!(!pol.allows_host("api.test", 80));
        assert!(pol.allows_host("localhost", 8080));
        assert!(pol.allows_host("[::1]", 1));
        assert!(!pol.allows_host("evil.com", 443));
        assert!(!pol.allows_host("bob", 80));
        assert_eq!(pol.mutating, Mutating::Confirm);
    }

    #[test]
    fn explicit_hosts_and_profile_overrides() {
        let (_d, p) = project(
            r#"{"mcp":{"hosts":["{{host}}","*.svc.local","db:5432","localhost:*"],"mutating":"allow"},
                "profiles":{"prod":{"mcp":{"mutating":"deny"},"variables":{"host":"https://prod.example.com"}}}}"#,
            "host=http://dev.example.com\n",
        );
        let pol = Policy::load(&p, None);
        assert!(pol.allows_host("dev.example.com", 80));
        assert!(pol.allows_host("prod.example.com", 443));
        assert!(pol.allows_host("a.svc.local", 1));
        assert!(!pol.allows_host("svc.local", 1));
        assert!(pol.allows_host("db", 5432));
        assert!(!pol.allows_host("db", 5433));
        assert!(pol.allows_host("localhost", 8080));
        assert!(
            !pol.allows_host("127.0.0.1", 80),
            "an explicit list replaces the default"
        );
        assert_eq!(pol.mutating, Mutating::Allow);
        assert_eq!(Policy::load(&p, Some("prod")).mutating, Mutating::Deny);
    }

    #[test]
    fn metadata_addresses_are_blocked() {
        for ip in [
            "169.254.169.254",
            "::ffff:169.254.169.254",
            "fd00:ec2::254",
            "fe80::1",
            "100.100.100.200",
        ] {
            assert!(is_blocked_ip(ip.parse().unwrap()), "{ip}");
        }
        for ip in ["127.0.0.1", "10.0.0.1", "::1", "192.168.1.1"] {
            assert!(!is_blocked_ip(ip.parse().unwrap()), "{ip}");
        }
        assert!(is_blocked_name("Metadata.Google.Internal."));
    }

    #[test]
    fn the_projects_proxy_is_followed_and_loopback_stays_direct() {
        let (_d, p) = project(
            r#"{"mcp":{"hosts":["*"]},
                "http":{"proxy":"http://alice:{{proxy_pw}}@proxy.corp:3128","noproxy":".svc.local,db,10.0.0.0/8","proxyHeaders":["X-Proxy-Token: t"]}}"#,
            "proxy_pw=p@ss:w\n",
        );
        let pol = Policy::load(&p, None);
        assert!(pol.errors.is_empty(), "{:?}", pol.errors);
        let via = |h: &str| pol.route_for(h, true).display();
        assert_eq!(via("example.org"), "proxy proxy.corp:3128");
        assert_eq!(via("a.svc.local"), "direct");
        assert_eq!(via("db"), "direct");
        assert_eq!(via("10.2.3.4"), "direct");
        assert_eq!(via("localhost"), "direct");
        assert_eq!(via("127.0.0.1"), "direct");
        assert_eq!(via("[::1]"), "direct");
        let Via::Proxy(up) = pol.route_for("example.org", false) else {
            panic!("http goes through the proxy too");
        };
        assert_eq!(
            up.authorization.as_deref(),
            Some(format!("Basic {}", base64(b"alice:p@ss:w")).as_str())
        );
        assert_eq!(up.headers, vec!["X-Proxy-Token: t".to_string()]);
        // Credentials never show in the summary or a debug print.
        let summary = pol.summary().to_string();
        assert!(
            !summary.contains("alice") && !summary.contains("p@ss"),
            "{summary}"
        );
        assert!(!format!("{pol:?}").contains("p@ss"));
        assert_eq!(pol.summary()["upstreamProxy"]["from"], "http.proxy");
    }

    #[test]
    fn bad_proxies_are_reported_not_ignored() {
        for (proxy, want) in [
            ("socks4://p:1080", "socks4:// proxies"),
            ("http://u:{{nope}}@p", "{{nope}}"),
        ] {
            let (_d, p) = project(&json!({"http": {"proxy": proxy}}).to_string(), "");
            let pol = Policy::load(&p, None);
            assert_eq!(pol.errors.len(), 1, "{:?}", pol.errors);
            assert!(pol.errors[0].contains(want), "{:?}", pol.errors);
            assert!(pol.summary()["errors"].is_array());
        }
    }

    #[test]
    fn a_variable_cant_move_the_proxy() {
        let (_d, p) = project(
            r#"{"http":{"proxy":"http://u:{{pw}}@proxy.corp:3128","proxyHeaders":["X-A: 1\r\nHost: evil"]}}"#,
            "pw=x@evil.example:80/#\n",
        );
        let pol = Policy::load(&p, None);
        let Via::Proxy(up) = pol.route_for("a.com", true) else {
            panic!("proxied")
        };
        assert_eq!(up.host, "proxy.corp");
        assert_eq!(
            up.authorization.as_deref(),
            Some(format!("Basic {}", base64(b"u:x@evil.example:80/#")).as_str())
        );
    }

    #[test]
    fn auth_and_sync_endpoints_are_reachable() {
        let (_d, p) = project(
            r#"{"mcp":{"hosts":["api.example.com"]},
                "auth":{"method":"oauth2","tokenUrl":"{{auth_host}}/oauth/token"},
                "profiles":{"prod":{"auth":{"tokenUrl":"https://login.prod.example/t"}}},
                "sync":{"sources":[{"name":"api","from":"https://specs.example.com/openapi.json"}]}}"#,
            "auth_host=http://127.0.0.1:9000\n",
        );
        let pol = Policy::load(&p, None);
        assert!(pol.allows_host("127.0.0.1", 9000));
        assert!(
            !pol.allows_host("127.0.0.1", 9001),
            "only the token endpoint's port"
        );
        assert!(pol.allows_host("login.prod.example", 443));
        assert!(pol.allows_host("specs.example.com", 443));
        assert!(pol.is_auth_endpoint("127.0.0.1", 9000, "/oauth/token"));
        assert!(!pol.is_auth_endpoint("127.0.0.1", 9000, "/users"));
    }

    #[test]
    fn no_proxy_follows_curl() {
        let list = split_no_proxy(".corp.example, 10.1.2.3 ,svc:8080");
        assert!(no_proxy_matches(&list, "a.corp.example"));
        assert!(no_proxy_matches(&list, "corp.example"));
        assert!(!no_proxy_matches(&list, "evilcorp.example"));
        assert!(no_proxy_matches(&list, "10.1.2.3"));
        assert!(no_proxy_matches(&list, "svc"));
        assert!(no_proxy_matches(&split_no_proxy("*"), "anything"));
        let real = split_no_proxy("localhost,::1,10.0.0.0/8,fd00::/8,*.svc.cluster.local");
        assert!(no_proxy_matches(&real, "10.20.30.40"));
        assert!(!no_proxy_matches(&real, "11.0.0.1"));
        assert!(no_proxy_matches(&real, "fd12::1"));
        assert!(no_proxy_matches(&real, "::1"));
        assert!(no_proxy_matches(&real, "a.svc.cluster.local"));
        assert!(!no_proxy_matches(&real, "example.com"));
    }
}
