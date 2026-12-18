//! The gate: a small forward proxy on 127.0.0.1 that every agent run goes through (the
//! runner passes it to Hurl as `--proxy` and drops the project's own proxy settings). It
//! checks each connection's host against the project's policy, resolves the name itself
//! and refuses cloud metadata addresses, so a request, a redirect or a hook can't reach a
//! host the project did not allow. Plain `http://` requests show their method too, and
//! one that changes data is refused when the run was not approved.

use crate::policy::{self, Policy};
use serde_json::{json, Value};
use std::net::SocketAddr;
use std::sync::{Arc, Mutex};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};

/// The most a request head (request line and headers) may take.
const MAX_HEAD: usize = 64 * 1024;

pub struct Gate {
    pub url: String,
    blocked: Arc<Mutex<Vec<Value>>>,
    task: tokio::task::JoinHandle<()>,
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
                    if let Err(Some(entry)) = handle(stream, &policy, approved).await {
                        tracing::info!(target: "hurl_mcp", ?entry, "gate refused a connection");
                        log.lock().expect("gate log").push(entry);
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
        self.blocked.lock().expect("gate log").clone()
    }
}

impl Drop for Gate {
    fn drop(&mut self) {
        self.task.abort();
    }
}

/// `Err(Some(entry))`: refused, with what to report; `Err(None)`: a broken connection.
async fn handle(
    mut client: TcpStream,
    policy: &Policy,
    approved: bool,
) -> Result<(), Option<Value>> {
    let mut buf = Vec::with_capacity(4096);
    let head_end = loop {
        if let Some(i) = find_head_end(&buf) {
            break i;
        }
        if buf.len() > MAX_HEAD {
            let _ = refuse(&mut client, "request head too large").await;
            return Err(None);
        }
        let mut chunk = [0u8; 4096];
        let n = client.read(&mut chunk).await.map_err(|_| None)?;
        if n == 0 {
            return Err(None);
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
            return Err(None);
        };
        let mut upstream = match connect(policy, &host, port).await {
            Ok(s) => s,
            Err(reason) => {
                let _ = refuse(&mut client, &reason).await;
                return Err(Some(json!({"host": host, "port": port, "reason": reason})));
            }
        };
        client
            .write_all(b"HTTP/1.1 200 Connection established\r\n\r\n")
            .await
            .map_err(|_| None)?;
        if !rest.is_empty() {
            upstream.write_all(&rest).await.map_err(|_| None)?;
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
        return Err(None);
    };
    if url.scheme() != "http" {
        let reason = format!("{} requests can't go through the gate", url.scheme());
        let _ = refuse(&mut client, &reason).await;
        return Err(Some(json!({"url": target, "reason": reason})));
    }
    let host = url.host_str().unwrap_or_default().to_string();
    let port = url.port_or_known_default().unwrap_or(80);
    if !approved && policy::is_mutating(&method) {
        let reason = format!("{method} changes data and this run was not approved for it");
        let _ = refuse(&mut client, &reason).await;
        return Err(Some(
            json!({"host": host, "port": port, "method": method, "reason": reason}),
        ));
    }
    let mut upstream = match connect(policy, &host, port).await {
        Ok(s) => s,
        Err(reason) => {
            let _ = refuse(&mut client, &reason).await;
            return Err(Some(
                json!({"host": host, "port": port, "method": method, "reason": reason}),
            ));
        }
    };
    let mut path = url.path().to_string();
    if let Some(q) = url.query() {
        path.push('?');
        path.push_str(q);
    }
    // One request per connection: a kept-alive connection could name another host next.
    let mut out = format!("{method} {path} {version}\r\n");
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
    out.push_str("Connection: close\r\n\r\n");
    upstream.write_all(out.as_bytes()).await.map_err(|_| None)?;
    if !rest.is_empty() {
        upstream.write_all(&rest).await.map_err(|_| None)?;
    }
    let _ = tokio::io::copy_bidirectional(&mut client, &mut upstream).await;
    Ok(())
}

/// Connects to `host:port` if the policy allows it and no address it resolves to is a
/// blocked one; the address checked is the address used.
async fn connect(policy: &Policy, host: &str, port: u16) -> Result<TcpStream, String> {
    let name = policy::normalize_host(host);
    if policy::is_blocked_name(&name) {
        return Err(format!(
            "{name} is a cloud metadata service and is never reachable from an agent"
        ));
    }
    if !policy.allows_host(&name, port) {
        return Err(format!(
            "{name}:{port} is not one of this project's hosts. Allowed: {}. Add it to \"mcp\": {{\"hosts\": [...]}} in .hurl/settings.json to allow it.",
            policy.summary()["hosts"]
        ));
    }
    let addrs: Vec<SocketAddr> = tokio::net::lookup_host((name.as_str(), port))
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
}
