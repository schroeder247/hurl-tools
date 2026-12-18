//! What an agent may do in a project: which hosts its runs reach, whether requests that
//! change data run, and how much of a response it sees. Set in `.hurl/settings.json`
//! under `"mcp"` (and per profile under `profiles.<name>.mcp`); strict by default.

use crate::project::Project;
use serde_json::{json, Value};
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
    fn matches(&self, host: &str, port: u16) -> bool {
        if self.port.is_some_and(|p| p != port) {
            return false;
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
                            hosts.extend(url_host(&d.value));
                        }
                    }
                }
            }
        }
        hosts.sort_by_key(HostRule::display);
        hosts.dedup();
        Self {
            hosts,
            any_host,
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

    pub fn summary(&self) -> Value {
        json!({
            "hosts": if self.any_host { vec!["*".to_string()] } else { self.hosts.iter().map(HostRule::display).collect() },
            "mutating": self.mutating.as_str(),
            "scripts": self.scripts,
            "maxBodyBytes": self.max_body_bytes,
        })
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
            r#"{"profiles":{"prod":{"variables":{"host":"https://api.example.com"}}}}"#,
            "host=http://localhost:3000\nother=https://Auth.Example.com./x\nname=bob\n",
        );
        let pol = Policy::load(&p, None);
        assert!(pol.allows_host("api.example.com", 443));
        assert!(pol.allows_host("auth.example.com", 443));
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
}
