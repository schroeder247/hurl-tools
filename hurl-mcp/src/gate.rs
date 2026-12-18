//! The gate: a small forward proxy on 127.0.0.1 that every agent run goes through (the
//! runner passes it to Hurl as `--proxy` and drops the project's own proxy settings). It
//! checks each connection's host against the project's policy, resolves the name itself
//! and refuses cloud metadata addresses, so a request, a redirect or a hook can't reach a
//! host the project did not allow. Plain `http://` requests show their method too, and
//! one that changes data is refused when the run was not approved.
//!
//! Behind a corporate proxy the gate chains to it, the way the run would go without the
//! gate: the project's `http.proxy`, else the server's proxy environment variables (VS
//! Code passes its `http.proxy` there), with curl's `NO_PROXY` rules. The host check
//! happens first either way.

use crate::policy::{self, Policy, ProxyKind, Upstream, Via};
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// The most a request head (request line and headers) may take.
const MAX_HEAD: usize = 64 * 1024;

/// A connection out of the gate: plain TCP, or TLS to an https:// proxy.
trait Io: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Io for T {}
type Conn = Box<dyn Io>;

/// Why `open` gave no connection.
enum OpenError {
    /// The policy refused the host.
    Policy(String),
    /// The upstream proxy could not be reached or refused.
    Upstream(String),
}

pub struct Gate {
    pub url: String,
    blocked: Arc<Mutex<Vec<Value>>>,
    task: tokio::task::JoinHandle<()>,
}

/// Why a connection did not go out.
enum Refusal {
    /// The policy refused it: reported as `blockedByGate`.
    Policy(Value),
    /// The upstream proxy failed or refused it: reported as `proxyErrors`.
    Upstream(Value),
    /// A broken or malformed connection: nothing to report.
    Broken,
}

impl Gate {
    /// Starts a gate for one run. `approved`: requests that change data may pass.
    pub async fn start(policy: Arc<Policy>, approved: bool) -> std::io::Result<Self> {
        let listener = TcpListener::bind(("127.0.0.1", 0)).await?;
        let addr = listener.local_addr()?;
        let blocked = Arc::new(Mutex::new(Vec::new()));
        let log = blocked.clone();
        let task = tokio::spawn(async move {
            while let Ok((stream, _)) = listener.accept().await {
                let policy = policy.clone();
                let log = log.clone();
                tokio::spawn(async move {
                    match handle(stream, &policy, approved).await {
                        Err(Refusal::Policy(entry)) => {
                            tracing::info!(target: "hurl_mcp", ?entry, "gate refused a connection");
                            log.lock().expect("gate log").push(entry);
                        }
                        Err(Refusal::Upstream(mut entry)) => {
                            tracing::warn!(target: "hurl_mcp", ?entry, "upstream proxy failed");
                            entry["upstream"] = json!(true);
                            log.lock().expect("gate log").push(entry);
                        }
                        _ => {}
                    }
                });
            }
        });
        Ok(Self {
            url: format!("http://{addr}"),
            blocked,
            task,
        })
    }

    /// What the gate refused, in order.
    pub fn blocked(&self) -> Vec<Value> {
        self.log()
            .into_iter()
            .filter(|e| e.get("upstream").is_none())
            .collect()
    }

    /// Connections an upstream proxy failed or refused, in order.
    pub fn proxy_errors(&self) -> Vec<Value> {
        self.log()
            .into_iter()
            .filter_map(|mut e| e.as_object_mut()?.remove("upstream").map(|_| e))
            .collect()
    }

    fn log(&self) -> Vec<Value> {
        self.blocked.lock().expect("gate log").clone()
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn handle(mut client: TcpStream, policy: &Policy, approved: bool) -> Result<(), Refusal> {
    let mut buf = Vec::with_capacity(4096);
    let head_end = loop {
        if let Some(i) = find_head_end(&buf) {
            break i;
        }
        if buf.len() > MAX_HEAD {
            let _ = refuse(&mut client, "request head too large").await;
            return Err(Refusal::Broken);
        }
        let mut chunk = [0u8; 4096];
        let n = client.read(&mut chunk).await.map_err(|_| Refusal::Broken)?;
        if n == 0 {
            return Err(Refusal::Broken);
        }
        buf.extend_from_slice(&chunk[..n]);
    };
    let head = String::from_utf8_lossy(&buf[..head_end]).to_string();
    let rest = buf[head_end + 4..].to_vec();
    let mut lines = head.split("\r\n");
    let request_line = lines.next().unwrap_or_default();
    let mut parts = request_line.split_whitespace();
    let method = parts.next().unwrap_or_default().to_ascii_uppercase();
    let target = parts.next().unwrap_or_default().to_string();
    let version = parts.next().unwrap_or("HTTP/1.1").to_string();

    if method == "CONNECT" {
        // `host:port` of an https (or other TLS) request: the method inside is not visible.
        let Some((host, port)) = split_host_port(&target, 443) else {
            let _ = refuse(&mut client, "bad CONNECT target").await;
            return Err(Refusal::Broken);
        };
        let mut upstream = match open(policy, &host, port, true).await {
            Ok((s, Some(proxy))) => match tunnel(s, proxy, &host, port).await {
                Ok(s) => s,
                Err(reason) => {
                    let _ = fail(&mut client, &reason).await;
                    return Err(Refusal::Upstream(
                        json!({"host": host, "port": port, "proxy": proxy.display(), "reason": reason}),
                    ));
                }
            },
            Ok((s, None)) => s,
            Err(OpenError::Upstream(reason)) => {
                let _ = fail(&mut client, &reason).await;
                return Err(Refusal::Upstream(
                    json!({"host": host, "port": port, "reason": reason}),
                ));
            }
            Err(OpenError::Policy(reason)) => {
                let _ = refuse(&mut client, &reason).await;
                return Err(Refusal::Policy(
                    json!({"host": host, "port": port, "reason": reason}),
                ));
            }
        };
        client
            .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
            .await
            .map_err(|_| Refusal::Broken)?;
        if !rest.is_empty() {
            upstream
                .write_all(&rest)
                .await
                .map_err(|_| Refusal::Broken)?;
        }
        let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
        return Ok(());
    }

    // A plain http request in absolute form: `GET http://host:port/path HTTP/1.1`.
    let Ok(url) = url::Url::parse(&target) else {
        let _ = refuse(
            &mut client,
            "only absolute http:// requests and CONNECT go through the gate",
        )
        .await;
        return Err(Refusal::Broken);
    };
    if url.scheme() != "http" {
        let reason = format!("{} requests can't go through the gate", url.scheme());
        let _ = refuse(&mut client, &reason).await;
        return Err(Refusal::Policy(json!({"url": target, "reason": reason})));
    }
    let host = url.host_str().unwrap_or_default().to_string();
    let port = url.port_or_known_default().unwrap_or(80);
    if !approved
        && policy::is_mutating(&method)
        && !(method == "POST" && policy.is_auth_endpoint(&host, port, url.path()))
    {
        let reason = format!("{method} changes data and this run was not approved for it");
        let _ = refuse(&mut client, &reason).await;
        return Err(Refusal::Policy(
            json!({"host": host, "port": port, "method": method, "reason": reason}),
        ));
    }
    let (mut upstream, proxy) = match open(policy, &host, port, false).await {
        Ok(s) => s,
        Err(OpenError::Upstream(reason)) => {
            let _ = fail(&mut client, &reason).await;
            return Err(Refusal::Upstream(
                json!({"host": host, "port": port, "method": method, "reason": reason}),
            ));
        }
        Err(OpenError::Policy(reason)) => {
            let _ = refuse(&mut client, &reason).await;
            return Err(Refusal::Policy(
                json!({"host": host, "port": port, "method": method, "reason": reason}),
            ));
        }
    };
    // Direct: origin form. Through a proxy: the absolute URL, and the proxy's own headers.
    let request_target = match proxy {
        Some(_) => url.as_str().to_string(),
        None => {
            let mut path = url.path().to_string();
            if let Some(q) = url.query() {
                path.push('?');
                path.push_str(q);
            }
            path
        }
    };
    // One request per connection: a kept-alive connection could name another host next.
    let mut out = format!("{method} {request_target} {version}\r\n");
    for line in lines {
        let name = line
            .split(':')
            .next()
            .unwrap_or_default()
            .trim()
            .to_ascii_lowercase();
        if matches!(
            name.as_str(),
            "proxy-connection" | "proxy-authorization" | "connection" | "keep-alive"
        ) {
            continue;
        }
        out.push_str(line);
        out.push_str("\r\n");
    }
    if let Some(p) = proxy {
        out.push_str(&proxy_lines(p));
    }
    out.push_str("Connection: close\r\n\r\n");
    upstream
        .write_all(out.as_bytes())
        .await
        .map_err(|_| Refusal::Broken)?;
    if !rest.is_empty() {
        upstream
            .write_all(&rest)
            .await
            .map_err(|_| Refusal::Broken)?;
    }
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
    Ok(())
}

/// Checks `host:port` against the policy and opens the connection its route says:
/// straight to the host, through a SOCKS5 proxy (which then acts like a direct
/// connection), or to an http(s) proxy (returned, to speak to it).
async fn open<'p>(
    policy: &'p Policy,
    host: &str,
    port: u16,
    tls: bool,
) -> Result<(Conn, Option<&'p Upstream>), OpenError> {
    let name = policy::normalize_host(host);
    check(policy, &name, port).map_err(OpenError::Policy)?;
    let p = match policy.route_for(&name, tls) {
        Via::Direct => {
            return connect(&name, port)
                .await
                .map(|s| (Box::new(s) as Conn, None))
                .map_err(OpenError::Policy)
        }
        Via::Proxy(p) => p,
    };
    // The proxy resolves the name. Where this machine can resolve it too, the
    // addresses must not be metadata ones (corporate DNS often can't, and the
    // name was already checked against the policy).
    if let Ok(Ok(addrs)) = tokio::time::timeout(
        std::time::Duration::from_secs(2),
        tokio::net::lookup_host((name.as_str(), port)),
    )
    .await
    {
        if addrs.into_iter().any(|a| policy::is_blocked_ip(a.ip())) {
            return Err(OpenError::Policy(format!(
                "{name} resolves to a link-local or cloud metadata address, which an agent may never reach"
            )));
        }
    }
    let upstream_err = |e: String| {
        OpenError::Upstream(format!(
            "the upstream proxy {} for {name}: {e}",
            p.display()
        ))
    };
    let tcp = connect(&p.host, p.port).await.map_err(upstream_err)?;
    match p.kind {
        ProxyKind::Http => Ok((Box::new(tcp), Some(p))),
        ProxyKind::Https => {
            let tls = tokio_native_tls::TlsConnector::from(
                tokio_native_tls::native_tls::TlsConnector::new()
                    .map_err(|e| upstream_err(e.to_string()))?,
            );
            let s = tls
                .connect(&p.host, tcp)
                .await
                .map_err(|e| upstream_err(format!("TLS: {e}")))?;
            Ok((Box::new(s), Some(p)))
        }
        ProxyKind::Socks5 => {
            let s = socks5(tcp, p, &name, port).await.map_err(upstream_err)?;
            Ok((Box::new(s), None))
        }
    }
}

/// SOCKS5 (RFC 1928) `CONNECT` to `host:port` by name, with username and password
/// (RFC 1929) when the proxy URL has them.
async fn socks5(
    mut s: TcpStream,
    p: &Upstream,
    host: &str,
    port: u16,
) -> Result<TcpStream, String> {
    let io = |e: std::io::Error| format!("it closed the connection ({e})");
    let methods: &[u8] = if p.socks_credentials.is_some() {
        &[0x00, 0x02]
    } else {
        &[0x00]
    };
    let mut hello = vec![0x05, methods.len() as u8];
    hello.extend_from_slice(methods);
    let talk = async {
        s.write_all(&hello).await.map_err(io)?;
        let mut choice = [0u8; 2];
        s.read_exact(&mut choice).await.map_err(io)?;
        match (choice[0], choice[1]) {
            (0x05, 0x00) => {}
            (0x05, 0x02) => {
                let (user, pass) = p.socks_credentials.as_ref().ok_or("it wants credentials: put them in the proxy URL (socks5://user:{{proxy_password}}@host:port)")?;
                if user.len() > 255 || pass.len() > 255 {
                    return Err("its user name or password is over 255 bytes".to_string());
                }
                let mut auth = vec![0x01, user.len() as u8];
                auth.extend_from_slice(user.as_bytes());
                auth.push(pass.len() as u8);
                auth.extend_from_slice(pass.as_bytes());
                s.write_all(&auth).await.map_err(io)?;
                let mut status = [0u8; 2];
                s.read_exact(&mut status).await.map_err(io)?;
                if status[1] != 0 {
                    return Err("it refused the user name and password".to_string());
                }
            }
            (0x05, 0xff) if p.socks_credentials.is_none() => {
                return Err("it wants credentials: put them in the proxy URL (socks5://user:{{proxy_password}}@host:port)".to_string())
            }
            _ => return Err("it does not speak SOCKS5, or accepts none of our methods".to_string()),
        }
        if host.len() > 255 {
            return Err("the host name is over 255 bytes".to_string());
        }
        // By name (ATYP 3), or as an address when it is one.
        let mut req = vec![0x05, 0x01, 0x00];
        match host.parse::<std::net::IpAddr>() {
            Ok(std::net::IpAddr::V4(a)) => {
                req.push(0x01);
                req.extend_from_slice(&a.octets());
            }
            Ok(std::net::IpAddr::V6(a)) => {
                req.push(0x04);
                req.extend_from_slice(&a.octets());
            }
            Err(_) => {
                req.push(0x03);
                req.push(host.len() as u8);
                req.extend_from_slice(host.as_bytes());
            }
        }
        req.extend_from_slice(&port.to_be_bytes());
        s.write_all(&req).await.map_err(io)?;
        let mut head = [0u8; 4];
        s.read_exact(&mut head).await.map_err(io)?;
        if head[1] != 0 {
            let why = match head[1] {
                0x02 => "its rules refuse this host",
                0x03 => "the network is unreachable from it",
                0x04 => "the host is unreachable from it",
                0x05 => "the host refused the connection",
                0x06 => "the connection timed out",
                _ => "it failed",
            };
            return Err(format!(
                "it could not connect to {host}:{port}: {why} (SOCKS5 reply {})",
                head[1]
            ));
        }
        // The bound address that follows, which we don't need.
        let skip = match head[3] {
            0x01 => 4,
            0x04 => 16,
            0x03 => {
                let mut n = [0u8; 1];
                s.read_exact(&mut n).await.map_err(io)?;
                n[0] as usize
            }
            _ => return Err("its answer is malformed".to_string()),
        } + 2;
        let mut rest = vec![0u8; skip];
        s.read_exact(&mut rest).await.map_err(io)?;
        Ok(())
    };
    tokio::time::timeout(std::time::Duration::from_secs(30), talk)
        .await
        .map_err(|_| "it did not answer within 30 s".to_string())??;
    Ok(s)
}

/// The policy's answer for a host, before any connection.
fn check(policy: &Policy, name: &str, port: u16) -> Result<(), String> {
    if policy::is_blocked_name(name) {
        return Err(format!(
            "{name} is a cloud metadata service and is never reachable from an agent"
        ));
    }
    if let Ok(ip) = name.parse::<std::net::IpAddr>() {
        if policy::is_blocked_ip(ip) {
            return Err(format!(
                "{name} is a link-local or cloud metadata address, which an agent may never reach"
            ));
        }
    }
    if !policy.allows_host(name, port) {
        return Err(format!(
            "{name}:{port} is not one of this project's hosts. Allowed: {}. Add it to \"mcp\": {{\"hosts\": [...]}} in .hurl/settings.json to allow it.",
            policy.summary()["hosts"]
        ));
    }
    Ok(())
}

/// `Proxy-Authorization` and the project's proxy headers, as header lines.
fn proxy_lines(p: &Upstream) -> String {
    let mut out = String::new();
    if let Some(a) = &p.authorization {
        out.push_str(&format!("Proxy-Authorization: {a}\r\n"));
    }
    for h in &p.headers {
        let h = h.trim();
        if h.contains(':') && !h.contains(['\r', '\n']) {
            out.push_str(h);
            out.push_str("\r\n");
        }
    }
    out
}

/// Asks the upstream proxy for a tunnel to `host:port`.
async fn tunnel(mut s: Conn, proxy: &Upstream, host: &str, port: u16) -> Result<Conn, String> {
    let authority = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let req = format!(
        "CONNECT {authority} HTTP/1.1\r\nHost: {authority}\r\n{}\r\n",
        proxy_lines(proxy)
    );
    s.write_all(req.as_bytes())
        .await
        .map_err(|e| format!("the upstream proxy {} closed: {e}", proxy.display()))?;
    let mut buf = Vec::with_capacity(1024);
    let mut byte = [0u8; 1];
    // Byte by byte, so nothing after the proxy's answer is read away from the tunnel.
    let read = async {
        while find_head_end(&buf).is_none() {
            if buf.len() > MAX_HEAD {
                return Err("its answer was too long".to_string());
            }
            match s.read(&mut byte).await {
                Ok(0) => return Err("it closed the connection".to_string()),
                Ok(_) => buf.push(byte[0]),
                Err(e) => return Err(e.to_string()),
            }
        }
        Ok(())
    };
    tokio::time::timeout(std::time::Duration::from_secs(30), read)
        .await
        .map_err(|_| {
            format!(
                "the upstream proxy {} did not answer within 30 s",
                proxy.display()
            )
        })?
        .map_err(|e| format!("the upstream proxy {}: {e}", proxy.display()))?;
    let head = String::from_utf8_lossy(&buf);
    let status_line = head.lines().next().unwrap_or_default();
    let code: u16 = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|c| c.parse().ok())
        .unwrap_or(0);
    if (200..300).contains(&code) {
        return Ok(s);
    }
    let hint = match code {
        407 => ": it wants credentials. Put them in the proxy URL (`http://user:{{proxy_password}}@host:port`, with the password in .hurl/.env.local or a secret) or add a `Proxy-Authorization` line to http.proxyHeaders",
        403 => ": the proxy's own rules refuse this host",
        _ => "",
    };
    Err(format!(
        "the upstream proxy {} refused {authority} with {}{hint}",
        proxy.display(),
        status_line.trim()
    ))
}

/// Connects to `host:port`; no address it resolves to may be a blocked one, and the
/// address checked is the address used.
async fn connect(name: &str, port: u16) -> Result<TcpStream, String> {
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((name, port))
        .await
        .map_err(|e| format!("can't resolve {name}: {e}"))?
        .collect();
    if addrs.iter().any(|a| policy::is_blocked_ip(a.ip())) {
        return Err(format!(
            "{name} resolves to a link-local or cloud metadata address, which an agent may never reach"
        ));
    }
    let mut last = format!("{name} has no address");
    for a in addrs {
        match TcpStream::connect(a).await {
            Ok(s) => return Ok(s),
            Err(e) => last = format!("can't connect to {name}:{port}: {e}"),
        }
    }
    Err(last)
}

/// The upstream proxy failed: 502, so the run reports it as an error, not a refusal.
async fn fail(client: &mut TcpStream, reason: &str) -> std::io::Result<()> {
    let body = format!("hurl-tools mcp: {reason}\n");
    let resp = format!(
        "HTTP/1.1 502 Bad Gateway\r\nContent-Type: text/plain; charset=utf-8\r\nX-Hurl-Tools-Gate: upstream-error\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    client.write_all(resp.as_bytes()).await?;
    client.shutdown().await
}

async fn refuse(client: &mut TcpStream, reason: &str) -> std::io::Result<()> {
    let body = format!("Blocked by hurl-tools mcp: {reason}\n");
    let resp = format!(
        "HTTP/1.1 403 Forbidden\r\nContent-Type: text/plain; charset=utf-8\r\nX-Hurl-Tools-Gate: blocked\r\nConnection: close\r\nContent-Length: {}\r\n\r\n{body}",
        body.len()
    );
    client.write_all(resp.as_bytes()).await?;
    client.shutdown().await
}

fn find_head_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

/// `host:port`, `[v6]:port` or `host` (with `default`).
fn split_host_port(target: &str, default: u16) -> Option<(String, u16)> {
    if let Some(rest) = target.strip_prefix('[') {
        let (h, tail) = rest.split_once(']')?;
        let port = match tail.strip_prefix(':') {
            Some(p) => p.parse().ok()?,
            None => default,
        };
        return Some((h.to_string(), port));
    }
    match target.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => Some((h.to_string(), p.parse().ok()?)),
        _ if !target.is_empty() => Some((target.to_string(), default)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_ports() {
        assert_eq!(split_host_port("a.b:8443", 443), Some(("a.b".into(), 8443)));
        assert_eq!(split_host_port("[::1]:80", 443), Some(("::1".into(), 80)));
        assert_eq!(split_host_port("a.b", 443), Some(("a.b".into(), 443)));
        assert_eq!(split_host_port("a.b:x", 443), None);
    }

    /// A fake corporate proxy: answers CONNECT with `status`, then echoes the tunnel.
    async fn fake_proxy(status: &'static str) -> (u16, Arc<Mutex<Vec<String>>>) {
        let l = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = l.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let log = log.clone();
                tokio::spawn(async move {
                    let mut buf = Vec::new();
                    let mut b = [0u8; 1];
                    while find_head_end(&buf).is_none() {
                        if s.read(&mut b).await.unwrap_or(0) == 0 {
                            return;
                        }
                        buf.push(b[0]);
                    }
                    log.lock()
                        .unwrap()
                        .push(String::from_utf8_lossy(&buf).to_string());
                    let _ = s
                        .write_all(format!("HTTP/1.1 {status}\r\n\r\n").as_bytes())
                        .await;
                    let (mut r, mut w) = s.split();
                    let _ = tokio::io::copy(&mut r, &mut w).await;
                });
            }
        });
        (port, seen)
    }

    fn routed_policy(proxy_port: u16) -> Policy {
        Policy {
            hosts: vec![crate::policy::HostRule {
                host: "api.corp.test".into(),
                port: None,
            }],
            any_host: false,
            mutating: crate::policy::Mutating::Confirm,
            scripts: true,
            max_body_bytes: 1000,
            timeout_secs: 10,
            fallback: crate::policy::Fallback {
                http: Via::Direct,
                https: Via::Proxy(Upstream {
                    kind: ProxyKind::Http,
                    socks_credentials: None,
                    host: "127.0.0.1".into(),
                    port: proxy_port,
                    authorization: Some("Basic YTpi".into()),
                    headers: vec!["X-Proxy-Token: t".into(), "X-A: 1\r\nHost: evil".into()],
                }),
                no_proxy: vec![],
                source: "http.proxy",
            },
            auth_endpoints: vec![],
            errors: vec![],
        }
    }

    #[tokio::test]
    async fn chains_connect_to_the_upstream_proxy() {
        let (port, seen) = fake_proxy("200 Connection established").await;
        let gate = Gate::start(Arc::new(routed_policy(port)), false)
            .await
            .unwrap();
        let addr = gate.url.trim_start_matches("http://").to_string();
        let mut c = TcpStream::connect(&addr).await.unwrap();
        c.write_all(b"CONNECT api.corp.test:443 HTTP/1.1\r\nHost: api.corp.test:443\r\n\r\n")
            .await
            .unwrap();
        let mut head = vec![0u8; 39];
        c.read_exact(&mut head).await.unwrap();
        assert!(String::from_utf8_lossy(&head).starts_with("HTTP/1.1 200"));
        c.write_all(b"ping").await.unwrap();
        let mut pong = [0u8; 4];
        c.read_exact(&mut pong).await.unwrap();
        assert_eq!(&pong, b"ping", "bytes flow through the tunnel");
        let req = seen.lock().unwrap()[0].clone();
        assert!(
            req.starts_with("CONNECT api.corp.test:443 HTTP/1.1"),
            "{req}"
        );
        assert!(req.contains("Proxy-Authorization: Basic YTpi"), "{req}");
        assert!(req.contains("X-Proxy-Token: t"), "{req}");
        assert!(
            !req.contains("evil"),
            "a header with a line break is dropped: {req}"
        );

        // A host outside the policy never reaches the proxy.
        let mut c = TcpStream::connect(&addr).await.unwrap();
        c.write_all(b"CONNECT evil.test:443 HTTP/1.1\r\n\r\n")
            .await
            .unwrap();
        let mut out = String::new();
        let _ = c.read_to_string(&mut out).await;
        assert!(out.starts_with("HTTP/1.1 403"), "{out}");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        assert_eq!(seen.lock().unwrap().len(), 1);
        assert_eq!(gate.blocked().len(), 1);
    }

    /// A fake SOCKS5 proxy: optional user/password, records the target, then echoes.
    async fn fake_socks(
        creds: Option<(&'static str, &'static str)>,
    ) -> (u16, Arc<Mutex<Vec<String>>>) {
        let l = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = l.local_addr().unwrap().port();
        let seen = Arc::new(Mutex::new(Vec::new()));
        let log = seen.clone();
        tokio::spawn(async move {
            while let Ok((mut s, _)) = l.accept().await {
                let log = log.clone();
                tokio::spawn(async move {
                    let mut h = [0u8; 2];
                    s.read_exact(&mut h).await.unwrap();
                    let mut m = vec![0u8; h[1] as usize];
                    s.read_exact(&mut m).await.unwrap();
                    if let Some((user, pass)) = creds {
                        if !m.contains(&0x02) {
                            let _ = s.write_all(&[5, 0xff]).await;
                            return;
                        }
                        s.write_all(&[5, 2]).await.unwrap();
                        let mut v = [0u8; 2];
                        s.read_exact(&mut v).await.unwrap();
                        let mut u = vec![0u8; v[1] as usize];
                        s.read_exact(&mut u).await.unwrap();
                        let mut n = [0u8; 1];
                        s.read_exact(&mut n).await.unwrap();
                        let mut p = vec![0u8; n[0] as usize];
                        s.read_exact(&mut p).await.unwrap();
                        let ok = u == user.as_bytes() && p == pass.as_bytes();
                        s.write_all(&[1, if ok { 0 } else { 1 }]).await.unwrap();
                        if !ok {
                            return;
                        }
                    } else {
                        s.write_all(&[5, 0]).await.unwrap();
                    }
                    let mut r = [0u8; 4];
                    s.read_exact(&mut r).await.unwrap();
                    assert_eq!(r[3], 3, "the gate asks by name");
                    let mut n = [0u8; 1];
                    s.read_exact(&mut n).await.unwrap();
                    let mut name = vec![0u8; n[0] as usize + 2];
                    s.read_exact(&mut name).await.unwrap();
                    let port = u16::from_be_bytes([name[name.len() - 2], name[name.len() - 1]]);
                    let host = String::from_utf8_lossy(&name[..name.len() - 2]).to_string();
                    log.lock().unwrap().push(format!("{host}:{port}"));
                    let refuse = host.starts_with("refused.");
                    s.write_all(&[5, if refuse { 2 } else { 0 }, 0, 1, 127, 0, 0, 1, 0, 80])
                        .await
                        .unwrap();
                    let (mut r, mut w) = s.split();
                    let _ = tokio::io::copy(&mut r, &mut w).await;
                });
            }
        });
        (port, seen)
    }

    fn proxied(kind: ProxyKind, port: u16, socks: Option<(&str, &str)>) -> Policy {
        let mut p = routed_policy(port);
        let up = Via::Proxy(Upstream {
            kind,
            host: "127.0.0.1".into(),
            port,
            authorization: None,
            headers: vec![],
            socks_credentials: socks.map(|(u, p)| (u.into(), p.into())),
        });
        p.hosts.push(crate::policy::HostRule {
            host: "refused.corp.test".into(),
            port: None,
        });
        p.fallback.http = up.clone();
        p.fallback.https = up;
        p
    }

    async fn send(addr: &str, req: &str) -> String {
        let mut c = TcpStream::connect(addr).await.unwrap();
        c.write_all(req.as_bytes()).await.unwrap();
        let mut head = Vec::new();
        let mut b = [0u8; 1];
        while find_head_end(&head).is_none() {
            if c.read(&mut b).await.unwrap_or(0) == 0 {
                break;
            }
            head.push(b[0]);
        }
        if head.starts_with(b"HTTP/1.1 200 Connection") {
            c.write_all(b"ping").await.unwrap();
            let mut pong = [0u8; 4];
            c.read_exact(&mut pong).await.unwrap();
            head.extend_from_slice(&pong);
        } else if head.starts_with(b"HTTP/1.1 4") || head.starts_with(b"HTTP/1.1 5") {
            // The gate's own answer: it closes after the body.
            let mut rest = String::new();
            let _ = c.read_to_string(&mut rest).await;
            head.extend_from_slice(rest.as_bytes());
        }
        String::from_utf8_lossy(&head).to_string()
    }

    #[tokio::test]
    async fn chains_to_a_socks5_proxy_with_and_without_a_password() {
        for creds in [None, Some(("alice", "s3cret"))] {
            let (port, seen) = fake_socks(creds).await;
            let gate = Gate::start(Arc::new(proxied(ProxyKind::Socks5, port, creds)), false)
                .await
                .unwrap();
            let addr = gate.url.trim_start_matches("http://").to_string();
            let out = send(&addr, "CONNECT api.corp.test:443 HTTP/1.1\r\n\r\n").await;
            assert!(
                out.ends_with("ping"),
                "bytes flow through the SOCKS tunnel: {out}"
            );
            // Plain http goes through the tunnel in origin form.
            let out = send(
                &addr,
                "GET http://api.corp.test:8080/x?y=1 HTTP/1.1\r\nHost: api.corp.test:8080\r\n\r\n",
            )
            .await;
            assert!(out.starts_with("GET /x?y=1 HTTP/1.1"), "{out}");
            assert_eq!(
                *seen.lock().unwrap(),
                vec![
                    "api.corp.test:443".to_string(),
                    "api.corp.test:8080".to_string()
                ]
            );
            // The proxy refusing a host is an upstream error, not a policy one.
            let out = send(&addr, "CONNECT refused.corp.test:443 HTTP/1.1\r\n\r\n").await;
            assert!(out.starts_with("HTTP/1.1 502"), "{out}");
            assert!(out.contains("its rules refuse this host"), "{out}");
            assert_eq!(gate.proxy_errors().len(), 1);
            // The host check still comes first.
            let out = send(&addr, "CONNECT evil.test:443 HTTP/1.1\r\n\r\n").await;
            assert!(out.starts_with("HTTP/1.1 403"), "{out}");
        }
        // Wrong password, and no password where one is wanted.
        let (port, _) = fake_socks(Some(("alice", "s3cret"))).await;
        for (creds, want) in [
            (Some(("alice", "nope")), "refused the user name"),
            (None, "wants credentials"),
        ] {
            let gate = Gate::start(Arc::new(proxied(ProxyKind::Socks5, port, creds)), false)
                .await
                .unwrap();
            let addr = gate.url.trim_start_matches("http://").to_string();
            let out = send(&addr, "CONNECT api.corp.test:443 HTTP/1.1\r\n\r\n").await;
            assert!(
                out.starts_with("HTTP/1.1 502") && out.contains(want),
                "{out}"
            );
        }
    }

    /// An https:// proxy: TLS with a certificate made here, then CONNECT and echo.
    async fn fake_tls_proxy() -> (u16, String) {
        // RSA, since SChannel (Windows) imports only RSA keys from PKCS#8.
        use rsa::pkcs8::{EncodePrivateKey, LineEnding};
        let rsa = rsa::RsaPrivateKey::new(&mut rand::thread_rng(), 2048).unwrap();
        let key_pem = rsa.to_pkcs8_pem(LineEnding::LF).unwrap();
        let key = rcgen::KeyPair::from_pem(&key_pem).unwrap();
        let cert =
            rcgen::CertificateParams::new(vec!["localhost".to_string(), "127.0.0.1".to_string()])
                .unwrap()
                .self_signed(&key)
                .unwrap();
        let identity = tokio_native_tls::native_tls::Identity::from_pkcs8(
            cert.pem().as_bytes(),
            key_pem.as_bytes(),
        )
        .unwrap();
        let acceptor = tokio_native_tls::TlsAcceptor::from(
            tokio_native_tls::native_tls::TlsAcceptor::new(identity).unwrap(),
        );
        let l = TcpListener::bind(("127.0.0.1", 0)).await.unwrap();
        let port = l.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((s, _)) = l.accept().await {
                let acceptor = acceptor.clone();
                tokio::spawn(async move {
                    let Ok(mut s) = acceptor.accept(s).await else {
                        return;
                    };
                    let mut buf = Vec::new();
                    let mut b = [0u8; 1];
                    while find_head_end(&buf).is_none() {
                        if s.read(&mut b).await.unwrap_or(0) == 0 {
                            return;
                        }
                        buf.push(b[0]);
                    }
                    let _ = s
                        .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
                        .await;
                    let mut x = [0u8; 4];
                    if s.read_exact(&mut x).await.is_ok() {
                        let _ = s.write_all(&x).await;
                    }
                });
            }
        });
        (port, cert.pem())
    }

    #[tokio::test]
    async fn an_https_proxy_needs_a_trusted_certificate() {
        let (port, pem) = fake_tls_proxy().await;
        let mut policy = proxied(ProxyKind::Https, port, None);
        if let Via::Proxy(u) = &mut policy.fallback.https {
            u.host = "localhost".into();
        }
        let gate = Gate::start(Arc::new(policy), false).await.unwrap();
        let addr = gate.url.trim_start_matches("http://").to_string();
        // Not in the system's store: refused, and said why.
        let out = send(&addr, "CONNECT api.corp.test:443 HTTP/1.1\r\n\r\n").await;
        assert!(
            out.starts_with("HTTP/1.1 502") && out.contains("TLS"),
            "{out}"
        );
        // Trusted (OpenSSL reads SSL_CERT_FILE, as curl does): the tunnel works.
        #[cfg(target_os = "linux")]
        {
            let dir = tempfile::tempdir().unwrap();
            let ca = dir.path().join("ca.pem");
            std::fs::write(&ca, pem).unwrap();
            std::env::set_var("SSL_CERT_FILE", &ca);
            let out = send(&addr, "CONNECT api.corp.test:443 HTTP/1.1\r\n\r\n").await;
            std::env::remove_var("SSL_CERT_FILE");
            assert!(out.ends_with("ping"), "{out}");
        }
        #[cfg(not(target_os = "linux"))]
        let _ = pem;
    }

    #[tokio::test]
    async fn reports_a_proxy_that_refuses() {
        let (port, _) = fake_proxy("407 Proxy Authentication Required").await;
        let gate = Gate::start(Arc::new(routed_policy(port)), false)
            .await
            .unwrap();
        let addr = gate.url.trim_start_matches("http://").to_string();
        let mut c = TcpStream::connect(&addr).await.unwrap();
        c.write_all(b"CONNECT api.corp.test:443 HTTP/1.1\r\n\r\n")
            .await
            .unwrap();
        let mut out = String::new();
        let _ = c.read_to_string(&mut out).await;
        assert!(out.starts_with("HTTP/1.1 502"), "{out}");
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        let errs = gate.proxy_errors();
        assert_eq!(errs.len(), 1, "{errs:?}");
        assert!(errs[0]["reason"].as_str().unwrap().contains("credentials"));
        assert!(gate.blocked().is_empty(), "not a policy refusal");
        assert!(
            !errs[0].to_string().contains("YTpi"),
            "no credentials in reports"
        );
    }

    /// Malformed and confusing requests: the gate answers or closes, never panics, and
    /// never connects anywhere the policy doesn't allow.
    #[tokio::test]
    async fn survives_malformed_and_confusing_requests() {
        let (port, seen) = fake_proxy("200 Connection established").await;
        let gate = Gate::start(Arc::new(routed_policy(port)), false)
            .await
            .unwrap();
        let addr = gate.url.trim_start_matches("http://").to_string();
        let long = format!(
            "GET http://api.corp.test/{} HTTP/1.1\r\n",
            "a".repeat(70_000)
        );
        let cases: Vec<Vec<u8>> = vec![
            b"".to_vec(),
            b"\r\n\r\n".to_vec(),
            b"GARBAGE\r\n\r\n".to_vec(),
            b"CONNECT\r\n\r\n".to_vec(),
            b"CONNECT :443 HTTP/1.1\r\n\r\n".to_vec(),
            b"CONNECT [::1 HTTP/1.1\r\n\r\n".to_vec(),
            b"CONNECT api.corp.test:99999 HTTP/1.1\r\n\r\n".to_vec(),
            b"connect evil.test:443 HTTP/1.1\r\n\r\n".to_vec(),
            b"GET /relative HTTP/1.1\r\nHost: api.corp.test\r\n\r\n".to_vec(),
            // Userinfo and fragment tricks: the URL's real host is evil.test.
            b"GET http://api.corp.test@evil.test/ HTTP/1.1\r\n\r\n".to_vec(),
            b"GET http://evil.test#@api.corp.test/ HTTP/1.1\r\n\r\n".to_vec(),
            b"GET http://evil.test\\@api.corp.test/ HTTP/1.1\r\n\r\n".to_vec(),
            b"GET ftp://api.corp.test/ HTTP/1.1\r\n\r\n".to_vec(),
            b"GET http://169.254.169.254/ HTTP/1.1\r\n\r\n".to_vec(),
            b"CONNECT 169.254.169.254:80 HTTP/1.1\r\n\r\n".to_vec(),
            b"CONNECT [fd00:ec2::254]:80 HTTP/1.1\r\n\r\n".to_vec(),
            b"\xff\xfe\x00binary\r\n\r\n".to_vec(),
            long.into_bytes(),
        ];
        for case in &cases {
            let mut c = TcpStream::connect(&addr).await.unwrap();
            let _ = c.write_all(case).await;
            let _ = c.shutdown().await;
            let mut out = Vec::new();
            let _ =
                tokio::time::timeout(std::time::Duration::from_secs(5), c.read_to_end(&mut out))
                    .await
                    .expect("the gate answers or closes");
            let text = String::from_utf8_lossy(&out);
            assert!(
                out.is_empty() || text.starts_with("HTTP/1.1 403"),
                "{:?} -> {text}",
                String::from_utf8_lossy(&case[..case.len().min(80)])
            );
        }
        tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        // Only allowed CONNECT targets may reach the proxy; none of these is one.
        assert!(
            seen.lock().unwrap().is_empty(),
            "{:?}",
            seen.lock().unwrap()
        );
        // The gate still works afterwards.
        let mut c = TcpStream::connect(&addr).await.unwrap();
        c.write_all(b"CONNECT api.corp.test:443 HTTP/1.1\r\n\r\n")
            .await
            .unwrap();
        let mut head = vec![0u8; 12];
        c.read_exact(&mut head).await.unwrap();
        assert_eq!(&head, b"HTTP/1.1 200");
    }
}
