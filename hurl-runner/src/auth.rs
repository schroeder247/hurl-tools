//! Authentication set up once in `.hurl/settings.json` (`"auth": {...}`), at the
//! workspace, project or profile level, the nearest winning.
//!
//! The binary owns all of it: reading credentials (from settings, variables, secrets or
//! the environment), getting OAuth 2 tokens, caching and refreshing them, signing JWTs,
//! and putting the result on every request. Every credential and token is passed to Hurl
//! as a secret, so it is masked in output, reports, traces and the cache.
//!
//! A request keeps its own `Authorization` header (or the API key's header, or
//! `[BasicAuth]`), and `# @auth none` above a request turns auth off for it. Files with
//! such requests run request by request, so each one gets what it asked for.
//!
//! See `docs/AUTH.md`.

use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use base64::Engine;
use once_cell::sync::Lazy;
use regex::Regex;
use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Where OAuth 2 tokens are cached, under the workspace's top level. Gitignored with the
/// rest of `.hurl/cache/`.
pub const TOKEN_CACHE_DIR: &str = ".hurl/cache/auth";

/// The secret that carries the token or key a request is sent with. A `.hurl` file can
/// use it too (`{{hurl_auth_token}}`), for a placement settings can't describe.
pub const TOKEN_SECRET: &str = "hurl_auth_token";

/// Refresh a token this long before it expires.
const EXPIRY_SKEW_SECS: u64 = 60;

/// The methods `auth.method` accepts.
pub const METHODS: &[&str] = &[
    "none",
    "basic",
    "bearer",
    "apiKey",
    "oauth2",
    "jwt",
    "awsSigv4",
    "digest",
    "ntlm",
    "negotiate",
    "mtls",
];

/// The OAuth 2 flows `auth.flow` accepts.
pub const FLOWS: &[&str] = &[
    "clientCredentials",
    "password",
    "authorizationCode",
    "deviceCode",
    "refreshToken",
];

// ============================================================================
// Settings
// ============================================================================

/// A credential: a plain value (`{{variables}}` allowed), a secret from the keychain
/// (`HURL_SECRET_<name>` in CI), or an environment variable.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(untagged)]
pub enum Cred {
    Secret { secret: String },
    Env { env: String },
    Plain(String),
}

/// Where a token or key goes on each request.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Apply {
    /// Header name (default `Authorization`, or `X-API-Key` for an API key).
    pub header: Option<String>,
    /// Header value, `{token}` standing for the token (default `Bearer {token}`).
    pub format: Option<String>,
    /// Send as this query parameter instead of a header.
    pub query: Option<String>,
}

/// A client certificate (mTLS), with any method.
#[derive(Debug, Clone, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Certificate {
    /// A PEM file path, or the PEM text itself (from a secret).
    pub cert: Cred,
    /// The private key: a PEM file path, or the PEM text itself.
    pub key: Option<Cred>,
    pub password: Option<Cred>,
}

/// The `auth` block of `.hurl/settings.json`.
#[derive(Debug, Clone, Default, PartialEq, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AuthConfig {
    pub method: Option<String>,

    // basic, digest, ntlm, negotiate, oauth2 password
    pub username: Option<Cred>,
    pub password: Option<Cred>,

    // bearer
    pub token: Option<Cred>,

    // apiKey
    /// `header` (default) or `query`.
    #[serde(rename = "in")]
    pub location: Option<String>,
    /// Header or query parameter name.
    pub name: Option<String>,
    #[serde(alias = "key")]
    pub value: Option<Cred>,

    // oauth2
    pub flow: Option<String>,
    pub token_url: Option<String>,
    #[serde(alias = "authUrl")]
    pub authorization_url: Option<String>,
    pub device_authorization_url: Option<String>,
    pub client_id: Option<Cred>,
    pub client_secret: Option<Cred>,
    #[serde(default)]
    pub scopes: Vec<String>,
    pub audience: Option<String>,
    /// How the client authenticates to the token endpoint: `basic` (default) or `body`.
    pub client_auth: Option<String>,
    /// For `authorizationCode`: the redirect URI registered with the provider. Default
    /// `http://127.0.0.1:<redirectPort>/callback`.
    pub redirect_uri: Option<String>,
    /// For `authorizationCode`: the loopback port to listen on (default: any free port).
    pub redirect_port: Option<u16>,
    /// For `authorizationCode`: send a PKCE challenge (default true).
    pub pkce: Option<bool>,
    /// A refresh token to start from (CI: a secret), for `refreshToken` or any flow.
    pub refresh_token: Option<Cred>,
    /// Extra form parameters for the token request (e.g. `resource`).
    #[serde(default)]
    pub token_params: BTreeMap<String, Cred>,
    /// Extra query parameters for the authorization URL (e.g. `prompt`).
    #[serde(default)]
    pub auth_params: BTreeMap<String, Cred>,

    // jwt
    /// `HS256` (default), `HS384`, `HS512`, `RS256`, `RS384` or `RS512`.
    pub algorithm: Option<String>,
    /// HMAC secret, or RSA private key (PEM text or file).
    pub secret: Option<Cred>,
    /// Claims; string values may use `{{variables}}`. `iat` and `exp` are set for you.
    #[serde(default)]
    pub claims: serde_json::Map<String, Value>,
    /// Seconds until `exp` (default 300).
    pub expires_in: Option<u64>,
    /// `kid` header.
    pub key_id: Option<String>,

    // awsSigv4
    pub region: Option<String>,
    pub service: Option<String>,
    pub access_key_id: Option<Cred>,
    pub secret_access_key: Option<Cred>,
    pub session_token: Option<Cred>,

    // any
    pub certificate: Option<Certificate>,
    pub apply: Option<Apply>,
}

impl AuthConfig {
    pub fn method(&self) -> &str {
        self.method.as_deref().unwrap_or("none")
    }

    pub fn flow(&self) -> &str {
        self.flow.as_deref().unwrap_or("clientCredentials")
    }

    /// Reads the `auth` value of settings: an object, `"none"` or `null`.
    pub fn from_value(v: &Value) -> Result<Option<Self>> {
        match v {
            Value::Null => Ok(None),
            Value::String(s) if s == "none" => Ok(None),
            Value::Object(_) => {
                let cfg: Self = serde_json::from_value(v.clone())
                    .context("reading the auth settings (.hurl/settings.json \"auth\")")?;
                if cfg.method() == "none" {
                    return Ok(None);
                }
                if !METHODS.contains(&cfg.method()) {
                    bail!(
                        "unknown auth method {:?}: use one of {}",
                        cfg.method(),
                        METHODS.join(", ")
                    );
                }
                if cfg.method() == "oauth2" && !FLOWS.contains(&cfg.flow()) {
                    bail!(
                        "unknown OAuth 2 flow {:?}: use one of {}",
                        cfg.flow(),
                        FLOWS.join(", ")
                    );
                }
                Ok(Some(cfg))
            }
            other => bail!("\"auth\" must be an object or \"none\", not {other}"),
        }
    }
}

/// Lays `over` (a nearer level or a profile) over `base`: key by key, unless `over` names
/// another method, which replaces the block. `"none"` turns auth off.
pub fn overlay(base: &mut Value, over: &Value) {
    let other_method = over.get("method").is_some() && over.get("method") != base.get("method");
    if !over.is_object() || !base.is_object() || other_method {
        *base = over.clone();
        return;
    }
    crate::levels::merge(base, over.clone());
}

// ============================================================================
// Resolving credentials
// ============================================================================

static VAR: Lazy<Regex> =
    Lazy::new(|| Regex::new(r"\{\{\s*([A-Za-z_][A-Za-z0-9_.\-]*)\s*\}\}").expect("valid regex"));

/// Values credentials are read from.
#[derive(Debug, Clone, Default)]
pub struct Resolver {
    pub vars: BTreeMap<String, String>,
    pub secrets: BTreeMap<String, String>,
}

impl Resolver {
    /// Variables, then secrets (settings, `--secret`, then `HURL_SECRET_<name>`).
    pub fn new(vars: BTreeMap<String, String>, secrets: BTreeMap<String, String>) -> Self {
        Self { vars, secrets }
    }

    fn secret(&self, name: &str) -> Option<String> {
        self.secrets
            .get(name)
            .cloned()
            .or_else(|| std::env::var(format!("HURL_SECRET_{name}")).ok())
    }

    /// Fills `{{name}}` from variables or secrets. Returns whether a secret was used.
    pub fn template(&self, text: &str, what: &str) -> Result<(String, bool)> {
        let mut missing = Vec::new();
        let mut used_secret = false;
        let out = VAR.replace_all(text, |c: &regex::Captures| {
            let name = &c[1];
            if let Some(v) = self.vars.get(name) {
                v.clone()
            } else if let Some(v) = self.secret(name) {
                used_secret = true;
                v
            } else {
                missing.push(name.to_string());
                String::new()
            }
        });
        if !missing.is_empty() {
            bail!(
                "auth {what}: no variable or secret named {}",
                missing.join(", ")
            );
        }
        Ok((out.into_owned(), used_secret))
    }

    /// The value of a credential.
    pub fn cred(&self, cred: &Cred, what: &str) -> Result<String> {
        match cred {
            Cred::Plain(s) => Ok(self.template(s, what)?.0),
            Cred::Secret { secret } => self.secret(secret).with_context(|| {
                format!(
                    "auth {what}: the secret {secret:?} is not set. Set it with \"Hurl: Set Secret\" or as HURL_SECRET_{secret}"
                )
            }),
            Cred::Env { env } => std::env::var(env)
                .with_context(|| format!("auth {what}: the environment variable {env} is not set")),
        }
    }

    fn opt(&self, cred: &Option<Cred>, what: &str) -> Result<Option<String>> {
        cred.as_ref().map(|c| self.cred(c, what)).transpose()
    }

    fn need(&self, cred: &Option<Cred>, what: &str) -> Result<String> {
        match cred {
            Some(c) => self.cred(c, what),
            None => bail!("auth: \"{what}\" is required for this method"),
        }
    }
}

// ============================================================================
// What a request is sent with
// ============================================================================

/// Auth ready to put on requests.
#[derive(Debug, Clone, Default)]
pub struct Applied {
    pub method: String,
    /// Hurl options for every request (`--user`, `--digest`, `--aws-sigv4`, `--cert`...).
    pub args: Vec<String>,
    /// A header for every request: name and value.
    pub header: Option<(String, String)>,
    /// A query parameter for every request: name and value.
    pub query: Option<(String, String)>,
    /// Values to mask everywhere, by secret name.
    pub secrets: BTreeMap<String, String>,
    /// Files written for this run (client certificates given as text).
    pub temp_files: Vec<std::sync::Arc<tempfile::TempPath>>,
    /// The token, when there is one (OAuth 2, JWT).
    pub token: Option<TokenState>,
}

impl Applied {
    /// The header a request can set itself to override auth.
    fn own_header(&self) -> &str {
        self.header
            .as_ref()
            .map(|(n, _)| n.as_str())
            .unwrap_or("Authorization")
    }

    /// Hurl options for a run where every request gets auth.
    pub fn args(&self) -> Vec<String> {
        let mut out = self.args.clone();
        if let Some((name, value)) = &self.header {
            out.extend(["--header".into(), format!("{name}: {value}")]);
        }
        out
    }

    /// Hurl options for one request, given what it says itself.
    pub fn entry_args(&self, request: &RequestAuth) -> Vec<String> {
        if request.off {
            return Vec::new();
        }
        let own = self.own_header();
        let has_own = request.headers.iter().any(|h| h.eq_ignore_ascii_case(own))
            || (own.eq_ignore_ascii_case("Authorization") && request.basic_auth);
        if has_own {
            // The request's own credentials win: keep only the client certificate.
            return self.cert_args();
        }
        let mut out = self.args.clone();
        if let Some((name, value)) = &self.header {
            out.extend(["--header".into(), format!("{name}: {value}")]);
        }
        out
    }

    /// The header this adds to one request, unless it has its own or auth is off. Hurl
    /// makes the value itself for some methods (basic, digest, SigV4).
    pub fn entry_header(&self, request: &RequestAuth) -> Option<&str> {
        let own = self.own_header();
        let makes = self.header.is_some() || self.args.len() > self.cert_args().len();
        let has_own = request.headers.iter().any(|h| h.eq_ignore_ascii_case(own))
            || (own.eq_ignore_ascii_case("Authorization") && request.basic_auth);
        (makes && !request.off && !has_own).then_some(own)
    }

    /// The query parameter to add to one request, unless it has its own or auth is off.
    pub fn entry_query(&self, request: &RequestAuth) -> Option<(String, String)> {
        let (name, _) = self.query.as_ref()?;
        if request.off || request.query.iter().any(|q| q == name) {
            return None;
        }
        // A template: the value itself goes to Hurl as a secret.
        Some((name.clone(), format!("{{{{{TOKEN_SECRET}}}}}")))
    }

    fn cert_args(&self) -> Vec<String> {
        let mut out = Vec::new();
        let mut it = self.args.iter();
        while let Some(a) = it.next() {
            if a == "--cert" || a == "--key" {
                out.push(a.clone());
                if let Some(v) = it.next() {
                    out.push(v.clone());
                }
            }
        }
        out
    }

    /// Whether `content` has requests that need something other than the defaults (their
    /// own credentials, `# @auth none`) or a query parameter, so the file runs request by
    /// request.
    pub fn per_request(&self, content: &str) -> bool {
        if self.query.is_some() {
            return true;
        }
        let own = self.own_header();
        requests(content).iter().any(|r| {
            r.off
                || r.headers.iter().any(|h| h.eq_ignore_ascii_case(own))
                || (own.eq_ignore_ascii_case("Authorization") && r.basic_auth)
        })
    }
}

/// What one request says about auth.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RequestAuth {
    /// `# @auth none` above it.
    pub off: bool,
    /// Its own header names.
    pub headers: Vec<String>,
    /// Its own query parameter names.
    pub query: Vec<String>,
    /// It has `[BasicAuth]`.
    pub basic_auth: bool,
}

/// What each request of `content` says about auth, in order. Empty if it does not parse.
pub fn requests(content: &str) -> Vec<RequestAuth> {
    let Ok(file) = hurl_core::parser::parse_hurl_file(content) else {
        return Vec::new();
    };
    let lines: Vec<&str> = content.lines().collect();
    file.entries
        .iter()
        .map(|entry| {
            let req = &entry.request;
            let line = req.url.source_info.start.line;
            RequestAuth {
                off: auth_directive(&lines, line).as_deref() == Some("none"),
                headers: req.headers.iter().map(|h| h.key.to_string()).collect(),
                query: url_query_names(&req.url.to_string())
                    .into_iter()
                    .chain(req.querystring_params().iter().map(|p| p.key.to_string()))
                    .collect(),
                basic_auth: req.basic_auth().is_some(),
            }
        })
        .collect()
}

/// The names of the query parameters written in a URL (`?a=1&b`), decoded.
fn url_query_names(url: &str) -> Vec<String> {
    let Some((_, q)) = url.split_once('?') else {
        return Vec::new();
    };
    let q = q.split('#').next().unwrap_or("");
    url::form_urlencoded::parse(q.as_bytes())
        .map(|(k, _)| k.into_owned())
        .filter(|k| !k.is_empty())
        .collect()
}

/// The value of an `# @auth <value>` comment in the block right above `line` (1-based).
pub fn auth_directive(lines: &[&str], line: usize) -> Option<String> {
    let mut l = line.saturating_sub(1);
    while l > 0 {
        let above = lines.get(l - 1)?.trim();
        if !above.starts_with('#') {
            break;
        }
        let d = above.trim_start_matches('#').trim();
        if let Some(v) = d.strip_prefix("@auth") {
            if v.is_empty() || v.starts_with(char::is_whitespace) {
                return Some(v.trim().to_string());
            }
        }
        l -= 1;
    }
    None
}

// ============================================================================
// Preparing auth for a run
// ============================================================================

/// HTTP settings the token requests share with the run.
#[derive(Debug, Clone, Default)]
pub struct HttpOpts {
    pub proxy: Option<String>,
    pub noproxy: Option<String>,
    pub cacert: Option<PathBuf>,
    pub insecure: bool,
    /// Client certificate and key files, for providers that want mTLS.
    pub cert: Option<String>,
    pub key: Option<String>,
    pub timeout: Option<Duration>,
}

/// How a sign-in that needs a person (browser or device code) may go.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interaction {
    /// Fail with "sign in first" (editors and CI).
    Never,
    /// Print the URL or code on stderr and open the browser.
    Terminal,
    /// Print each step as a JSON line on stdout (`{"event":"open","url":…}`); the editor
    /// opens the browser or shows the code.
    Json,
}

/// What `prepare` needs besides the settings.
#[derive(Debug, Clone)]
pub struct AuthContext {
    pub resolver: Resolver,
    /// The folder whose `.hurl/cache/auth/` keeps tokens (the workspace's top level).
    pub cache_root: PathBuf,
    pub http: HttpOpts,
    pub interaction: Interaction,
    /// The active profile, for messages and the token cache.
    pub profile: Option<String>,
    /// Get a new token even if the cached one is valid.
    pub force_refresh: bool,
}

/// Turns the settings into what each request is sent with. OAuth 2 tokens are read from
/// the cache, refreshed, or fetched here.
pub fn prepare(cfg: &AuthConfig, cx: &AuthContext) -> Result<Applied> {
    let r = &cx.resolver;
    let mut a = Applied {
        method: cfg.method().to_string(),
        ..Default::default()
    };
    match cfg.method() {
        "basic" | "digest" | "ntlm" => {
            let user = r.need(&cfg.username, "username")?;
            let pass = r.opt(&cfg.password, "password")?.unwrap_or_default();
            if !pass.is_empty() {
                a.secrets.insert("hurl_auth_password".into(), pass.clone());
            }
            match cfg.method() {
                "digest" => a.args.push("--digest".into()),
                "ntlm" => a.args.push("--ntlm".into()),
                _ => {}
            }
            a.args.extend(["--user".into(), format!("{user}:{pass}")]);
        }
        "negotiate" => {
            // curl needs a user to turn Negotiate on; the values are not used.
            let user = r.opt(&cfg.username, "username")?.unwrap_or_default();
            a.args
                .extend(["--negotiate".into(), "--user".into(), format!("{user}:")]);
        }
        "bearer" => {
            let token = r.need(&cfg.token, "token")?;
            apply_token(&mut a, cfg, &token, "Authorization", "Bearer {token}");
        }
        "apiKey" => {
            let key = r.need(&cfg.value, "value")?;
            let location = cfg.location.as_deref().unwrap_or("header");
            match location {
                "query" => {
                    let name = cfg.name.clone().unwrap_or_else(|| "api_key".into());
                    a.secrets.insert(TOKEN_SECRET.into(), key.clone());
                    a.query = Some((name, key));
                }
                "header" => {
                    let name = cfg.name.clone().unwrap_or_else(|| "X-API-Key".into());
                    let format = cfg
                        .apply
                        .as_ref()
                        .and_then(|ap| ap.format.clone())
                        .unwrap_or_else(|| "{token}".into());
                    a.secrets.insert(TOKEN_SECRET.into(), key.clone());
                    a.header = Some((name, format.replace("{token}", &key)));
                }
                other => bail!("auth apiKey: \"in\" must be header or query, not {other:?}"),
            }
        }
        "oauth2" => {
            let state = oauth2_token(cfg, cx)?;
            apply_token(
                &mut a,
                cfg,
                &state.access_token,
                "Authorization",
                "Bearer {token}",
            );
            a.token = Some(state);
        }
        "jwt" => {
            let (token, exp) = sign_jwt(cfg, r)?;
            apply_token(&mut a, cfg, &token, "Authorization", "Bearer {token}");
            a.token = Some(TokenState {
                access_token: token,
                expires_at: Some(exp),
                ..Default::default()
            });
        }
        "awsSigv4" => {
            let region = cfg
                .region
                .clone()
                .or_else(|| std::env::var("AWS_REGION").ok())
                .or_else(|| std::env::var("AWS_DEFAULT_REGION").ok())
                .context("auth awsSigv4: set \"region\" (or AWS_REGION)")?;
            let service = cfg
                .service
                .clone()
                .context("auth awsSigv4: set \"service\" (e.g. execute-api, s3)")?;
            let (region, _) = r.template(&region, "region")?;
            let (service, _) = r.template(&service, "service")?;
            let key_id = match &cfg.access_key_id {
                Some(c) => r.cred(c, "accessKeyId")?,
                None => std::env::var("AWS_ACCESS_KEY_ID")
                    .context("auth awsSigv4: set \"accessKeyId\" (or AWS_ACCESS_KEY_ID)")?,
            };
            let secret = match &cfg.secret_access_key {
                Some(c) => r.cred(c, "secretAccessKey")?,
                None => std::env::var("AWS_SECRET_ACCESS_KEY")
                    .context("auth awsSigv4: set \"secretAccessKey\" (or AWS_SECRET_ACCESS_KEY)")?,
            };
            let session = match &cfg.session_token {
                Some(c) => Some(r.cred(c, "sessionToken")?),
                None => std::env::var("AWS_SESSION_TOKEN").ok(),
            };
            a.secrets
                .insert("hurl_auth_aws_secret".into(), secret.clone());
            a.args.extend([
                "--aws-sigv4".into(),
                format!("aws:amz:{region}:{service}"),
                "--user".into(),
                format!("{key_id}:{secret}"),
            ]);
            if let Some(t) = session.filter(|t| !t.is_empty()) {
                a.secrets.insert(TOKEN_SECRET.into(), t.clone());
                a.header = Some(("X-Amz-Security-Token".into(), t));
            }
        }
        "mtls" => {
            if cfg.certificate.is_none() {
                bail!("auth mtls: set \"certificate\": {{ \"cert\": …, \"key\": … }}");
            }
        }
        "none" => {}
        other => bail!("unknown auth method {other:?}"),
    }
    if let Some(cert) = &cfg.certificate {
        certificate_args(&mut a, cert, r)?;
    }
    check_safe(&a)?;
    Ok(a)
}

/// Refuses values that would change the request's shape: a header name that is not a
/// token, or a line break or other control character in a header, query value or
/// `--user` (a token server could otherwise add headers of its choosing).
fn check_safe(a: &Applied) -> Result<()> {
    let control = |s: &str| s.chars().any(|c| c.is_control());
    if let Some((name, value)) = &a.header {
        if name.is_empty()
            || !name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"!#$%&'*+-.^_`|~".contains(&b))
        {
            bail!("auth: {name:?} is not a valid header name");
        }
        if control(value) {
            bail!("auth: the value for the {name} header has a line break or control character");
        }
    }
    if let Some((name, value)) = &a.query {
        if control(name) || control(value) {
            bail!("auth: the query parameter {name:?} has a line break or control character");
        }
    }
    let mut it = a.args.iter();
    while let Some(arg) = it.next() {
        if arg == "--user" && it.next().is_some_and(|u| control(u)) {
            bail!("auth: the user name or password has a line break or control character");
        }
    }
    Ok(())
}

fn apply_token(a: &mut Applied, cfg: &AuthConfig, token: &str, header: &str, format: &str) {
    a.secrets.insert(TOKEN_SECRET.into(), token.to_string());
    let ap = cfg.apply.clone().unwrap_or_default();
    if let Some(q) = ap.query {
        a.query = Some((q, token.to_string()));
        return;
    }
    let name = ap.header.unwrap_or_else(|| header.to_string());
    let format = ap.format.unwrap_or_else(|| format.to_string());
    a.header = Some((name, format.replace("{token}", token)));
}

/// `--cert`/`--key` for a client certificate. PEM text (from a secret) goes to a private
/// temporary file that lives as long as the run.
fn certificate_args(a: &mut Applied, cert: &Certificate, r: &Resolver) -> Result<()> {
    let mut file_for = |value: String, what: &str| -> Result<String> {
        if value.contains("-----BEGIN") {
            let mut f = tempfile::Builder::new()
                .prefix("hurl-auth-")
                .suffix(".pem")
                .tempfile()
                .with_context(|| format!("writing the client {what} to a temporary file"))?;
            f.write_all(value.as_bytes())?;
            let path = f.into_temp_path();
            let shown = path.display().to_string();
            a.temp_files.push(std::sync::Arc::new(path));
            Ok(shown)
        } else {
            Ok(value)
        }
    };
    let cert_path = file_for(r.cred(&cert.cert, "certificate.cert")?, "certificate")?;
    let password = r.opt(&cert.password, "certificate.password")?;
    let cert_arg = match &password {
        // curl's `file:password`; a colon in the path itself must be escaped.
        Some(p) => {
            a.secrets
                .insert("hurl_auth_cert_password".into(), p.clone());
            format!("{}:{p}", cert_path.replace(':', "\\:"))
        }
        None => cert_path,
    };
    a.args.extend(["--cert".into(), cert_arg]);
    if let Some(key) = &cert.key {
        let key_path = file_for(r.cred(key, "certificate.key")?, "key")?;
        a.args.extend(["--key".into(), key_path]);
    }
    Ok(())
}

// ============================================================================
// OAuth 2
// ============================================================================

/// A token and what is known about it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenState {
    pub access_token: String,
    #[serde(default)]
    pub token_type: Option<String>,
    #[serde(default)]
    pub refresh_token: Option<String>,
    /// Unix seconds. `None`: the provider did not say.
    #[serde(default)]
    pub expires_at: Option<u64>,
    #[serde(default)]
    pub scope: Option<String>,
    #[serde(default)]
    pub obtained_at: u64,
}

impl TokenState {
    pub fn valid(&self, now: u64) -> bool {
        !self.access_token.is_empty() && self.expires_at.is_none_or(|e| e > now + EXPIRY_SKEW_SECS)
    }
}

pub fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// The token cache file for `cfg`: one per provider, client, flow, scopes and user. Holds
/// no client secret or password.
pub fn cache_file(cfg: &AuthConfig, r: &Resolver, cache_root: &Path) -> PathBuf {
    use sha2::Digest;
    let mut h = sha2::Sha256::new();
    let parts = [
        cfg.flow().to_string(),
        cfg.token_url.clone().unwrap_or_default(),
        cfg.client_id
            .as_ref()
            .and_then(|c| r.cred(c, "clientId").ok())
            .unwrap_or_default(),
        cfg.scopes.join(" "),
        cfg.audience.clone().unwrap_or_default(),
        cfg.username
            .as_ref()
            .and_then(|c| r.cred(c, "username").ok())
            .unwrap_or_default(),
    ];
    for p in parts {
        h.update(r.template(&p, "").map(|t| t.0).unwrap_or(p).as_bytes());
        h.update([0]);
    }
    let hex: String = h.finalize()[..8]
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    cache_root.join(TOKEN_CACHE_DIR).join(format!("{hex}.json"))
}

pub fn read_cached(path: &Path) -> Option<TokenState> {
    serde_json::from_str(&fs::read_to_string(path).ok()?).ok()
}

fn write_cached(path: &Path, t: &TokenState) -> Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir).with_context(|| format!("creating {}", dir.display()))?;
        // Keep the folder out of git even where .hurl/cache/ is not ignored.
        let ignore = dir.join(".gitignore");
        if !ignore.exists() {
            let _ = fs::write(ignore, "*\n");
        }
    }
    let text = serde_json::to_string_pretty(t)?;
    // Write a sibling and rename it, so a run reading at the same time sees the old token
    // or the new one, never half of one.
    let tmp = path.with_extension(format!("json.{}.tmp", std::process::id()));
    let mut opts = fs::OpenOptions::new();
    opts.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut f = opts
        .open(&tmp)
        .with_context(|| format!("writing the token cache {}", path.display()))?;
    f.write_all(text.as_bytes())?;
    drop(f);
    fs::rename(&tmp, path)
        .with_context(|| format!("writing the token cache {}", path.display()))?;
    Ok(())
}

/// Caches `t`; a cache that can't be written costs a new token next run, not this run.
fn save(path: &Path, t: &TokenState) {
    if let Err(e) = write_cached(path, t) {
        crate::logging::warn_user(&format!("could not cache the auth token: {e:#}"));
    }
}

/// Removes the cached token. Returns whether there was one.
pub fn clear(cfg: &AuthConfig, cx: &AuthContext) -> bool {
    fs::remove_file(cache_file(cfg, &cx.resolver, &cx.cache_root)).is_ok()
}

/// A valid token for `cfg`: cached, refreshed, or new.
pub fn oauth2_token(cfg: &AuthConfig, cx: &AuthContext) -> Result<TokenState> {
    let r = &cx.resolver;
    let path = cache_file(cfg, r, &cx.cache_root);
    let cached = read_cached(&path);
    let now = now();
    if !cx.force_refresh {
        if let Some(t) = cached.as_ref().filter(|t| t.valid(now)) {
            tracing::debug!(cache = %path.display(), "auth: cached token is valid");
            return Ok(t.clone());
        }
    }
    // A refresh token: from the cache, else from settings.
    let refresh = cached
        .as_ref()
        .and_then(|t| t.refresh_token.clone())
        .map(Ok)
        .or_else(|| {
            cfg.refresh_token
                .as_ref()
                .map(|c| r.cred(c, "refreshToken"))
        });
    if let Some(refresh) = refresh {
        let refresh = refresh?;
        match token_request(
            cfg,
            cx,
            &[
                ("grant_type", "refresh_token".into()),
                ("refresh_token", refresh.clone()),
            ],
        ) {
            Ok(mut t) => {
                // Providers may not rotate the refresh token: keep the old one.
                t.refresh_token.get_or_insert(refresh);
                save(&path, &t);
                tracing::info!("auth: token refreshed");
                return Ok(t);
            }
            Err(e) if cfg.flow() == "refreshToken" => return Err(e),
            Err(e) => {
                tracing::warn!(error = %format!("{e:#}"), "auth: refresh failed, signing in again")
            }
        }
    }
    let t = match cfg.flow() {
        "clientCredentials" => {
            token_request(cfg, cx, &[("grant_type", "client_credentials".into())])?
        }
        "password" => {
            let user = r.need(&cfg.username, "username")?;
            let pass = r.need(&cfg.password, "password")?;
            token_request(
                cfg,
                cx,
                &[
                    ("grant_type", "password".into()),
                    ("username", user),
                    ("password", pass),
                ],
            )?
        }
        "refreshToken" => bail!("auth oauth2 refreshToken: set \"refreshToken\" (a secret)"),
        flow @ ("authorizationCode" | "deviceCode") => {
            if cx.interaction == Interaction::Never {
                bail!(
                    "auth: not signed in{} ({flow} flow). Sign in with \"Hurl: Sign In\" in VS Code or `hurl-tools auth login`.",
                    cx.profile.as_deref().map(|p| format!(" for profile {p}")).unwrap_or_default()
                );
            }
            if flow == "deviceCode" {
                device_code(cfg, cx)?
            } else {
                authorization_code(cfg, cx)?
            }
        }
        other => bail!("unknown OAuth 2 flow {other:?}"),
    };
    save(&path, &t);
    Ok(t)
}

/// The scopes as one string, if any.
fn scope(cfg: &AuthConfig, r: &Resolver) -> Result<Option<String>> {
    if cfg.scopes.is_empty() {
        return Ok(None);
    }
    let s: Vec<String> = cfg
        .scopes
        .iter()
        .map(|s| r.template(s, "scopes").map(|t| t.0))
        .collect::<Result<_>>()?;
    Ok(Some(s.join(" ")))
}

fn url_of(cfg_url: &Option<String>, r: &Resolver, what: &str) -> Result<String> {
    let u = cfg_url
        .as_ref()
        .with_context(|| format!("auth oauth2: \"{what}\" is required for this flow"))?;
    let u = r.template(u, what)?.0;
    // Only the web: a `file://` "token URL" in a cloned repository must not read files.
    let lower = u.to_ascii_lowercase();
    if !(lower.starts_with("https://") || lower.starts_with("http://")) {
        bail!("auth oauth2: \"{what}\" must be an http(s) URL, not {u:?}");
    }
    Ok(u)
}

/// POSTs a token request and reads the token response.
fn token_request(
    cfg: &AuthConfig,
    cx: &AuthContext,
    grant: &[(&str, String)],
) -> Result<TokenState> {
    let r = &cx.resolver;
    let url = url_of(&cfg.token_url, r, "tokenUrl")?;
    let mut form: Vec<(String, String)> = grant
        .iter()
        .map(|(k, v)| (k.to_string(), v.clone()))
        .collect();
    let refreshing = grant.iter().any(|(_, v)| v == "refresh_token");
    if let Some(s) = scope(cfg, r)? {
        // RFC 6749: a refresh may leave out the scope (same as before).
        if !refreshing {
            form.push(("scope".into(), s));
        }
    }
    if let Some(a) = &cfg.audience {
        form.push(("audience".into(), r.template(a, "audience")?.0));
    }
    for (k, v) in &cfg.token_params {
        form.push((k.clone(), r.cred(v, &format!("tokenParams.{k}"))?));
    }
    let mut headers = vec![("Accept".to_string(), "application/json".to_string())];
    client_auth(cfg, r, &mut form, &mut headers)?;
    let (status, body) = post_form(&url, &form, &headers, &cx.http)?;
    parse_token_response(status, &body, &url)
}

/// Client id and secret: HTTP Basic (default) or in the form (`clientAuth: "body"`).
fn client_auth(
    cfg: &AuthConfig,
    r: &Resolver,
    form: &mut Vec<(String, String)>,
    headers: &mut Vec<(String, String)>,
) -> Result<()> {
    let id = r.opt(&cfg.client_id, "clientId")?;
    let secret = r.opt(&cfg.client_secret, "clientSecret")?;
    match (id, secret) {
        (Some(id), Some(secret)) if cfg.client_auth.as_deref() != Some("body") => {
            let enc = |s: &str| form_encode(&[("", s)])[1..].to_string();
            let basic = base64::engine::general_purpose::STANDARD.encode(format!(
                "{}:{}",
                enc(&id),
                enc(&secret)
            ));
            headers.push(("Authorization".into(), format!("Basic {basic}")));
        }
        (Some(id), secret) => {
            form.push(("client_id".into(), id));
            if let Some(s) = secret {
                form.push(("client_secret".into(), s));
            }
        }
        (None, _) => {}
    }
    Ok(())
}

fn parse_token_response(status: u32, body: &str, url: &str) -> Result<TokenState> {
    let v: Value = serde_json::from_str(body).unwrap_or(Value::Null);
    if !(200..300).contains(&status) || !v["access_token"].as_str().is_some_and(|t| !t.is_empty()) {
        let err = v["error"].as_str().unwrap_or("");
        let desc = v["error_description"].as_str().unwrap_or("");
        let detail = if err.is_empty() {
            let snippet: String = body.chars().take(200).collect();
            format!("HTTP {status}: {snippet}")
        } else {
            format!("HTTP {status}: {err} {desc}")
        };
        bail!(
            "auth: the token request to {url} failed ({})",
            detail.trim()
        );
    }
    let obtained = now();
    Ok(TokenState {
        access_token: v["access_token"].as_str().unwrap_or("").to_string(),
        token_type: v["token_type"].as_str().map(String::from),
        refresh_token: v["refresh_token"].as_str().map(String::from),
        expires_at: v["expires_in"]
            .as_f64()
            .or_else(|| v["expires_in"].as_str().and_then(|s| s.trim().parse().ok()))
            .filter(|s| s.is_finite())
            .map(|s| obtained.saturating_add(s.max(0.0).min(u64::MAX as f64 / 2.0) as u64)),
        scope: v["scope"].as_str().map(String::from),
        obtained_at: obtained,
    })
}

/// `application/x-www-form-urlencoded`.
fn form_encode<K: AsRef<str>, V: AsRef<str>>(pairs: &[(K, V)]) -> String {
    let mut s = url::form_urlencoded::Serializer::new(String::new());
    for (k, v) in pairs {
        s.append_pair(k.as_ref(), v.as_ref());
    }
    s.finish()
}

/// The largest token or device response read.
const MAX_RESPONSE: usize = 1024 * 1024;

/// POSTs a form with libcurl (the same HTTP stack, proxy and CA settings as the run).
fn post_form(
    url: &str,
    form: &[(String, String)],
    headers: &[(String, String)],
    http: &HttpOpts,
) -> Result<(u32, String)> {
    let body = form_encode(form);
    let mut easy = curl::easy::Easy::new();
    easy.url(url)?;
    easy.post(true)?;
    easy.post_fields_copy(body.as_bytes())?;
    let mut list = curl::easy::List::new();
    list.append("Content-Type: application/x-www-form-urlencoded")?;
    for (k, v) in headers {
        list.append(&format!("{k}: {v}"))?;
    }
    easy.http_headers(list)?;
    easy.timeout(http.timeout.unwrap_or(Duration::from_secs(30)))?;
    easy.useragent(concat!("hurl-tools/", env!("CARGO_PKG_VERSION")))?;
    if let Some(p) = &http.proxy {
        easy.proxy(p)?;
    }
    if let Some(n) = &http.noproxy {
        easy.noproxy(n)?;
    }
    if let Some(c) = &http.cacert {
        easy.cainfo(c)?;
    }
    if http.insecure {
        easy.ssl_verify_peer(false)?;
        easy.ssl_verify_host(false)?;
    }
    if let Some(c) = &http.cert {
        easy.ssl_cert(c)?;
    }
    if let Some(k) = &http.key {
        easy.ssl_key(k)?;
    }
    let mut out = Vec::new();
    {
        let mut t = easy.transfer();
        t.write_function(|d| {
            // A token response is small: stop a server that sends without end.
            if out.len() + d.len() > MAX_RESPONSE {
                return Ok(0);
            }
            out.extend_from_slice(d);
            Ok(d.len())
        })?;
        let done = t.perform();
        drop(t);
        if let Err(e) = done {
            if e.is_write_error() {
                bail!(
                    "auth: the answer from {url} is larger than {} KiB",
                    MAX_RESPONSE / 1024
                );
            }
            return Err(anyhow::Error::new(e).context(format!("auth: could not reach {url}")));
        }
    }
    let status = easy.response_code()?;
    tracing::debug!(url, status, "auth: token endpoint answered");
    Ok((status, String::from_utf8_lossy(&out).into_owned()))
}

/// Prints a sign-in step for a person (stderr) or an editor (a JSON line on stdout).
fn announce(cx: &AuthContext, event: Value, text: &str) {
    match cx.interaction {
        Interaction::Json => {
            println!("{event}");
            let _ = std::io::stdout().flush();
        }
        _ => eprintln!("{text}"),
    }
}

fn random_token(bytes: usize) -> Result<String> {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).map_err(|e| anyhow::anyhow!("no randomness: {e}"))?;
    Ok(base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(buf))
}

/// The PKCE S256 challenge of `verifier`.
pub fn pkce_challenge(verifier: &str) -> String {
    use sha2::Digest;
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .encode(sha2::Sha256::digest(verifier.as_bytes()))
}

/// Authorization code with PKCE: the browser signs in, a loopback listener receives the
/// code.
fn authorization_code(cfg: &AuthConfig, cx: &AuthContext) -> Result<TokenState> {
    let r = &cx.resolver;
    let auth_url = url_of(&cfg.authorization_url, r, "authorizationUrl")?;
    let client_id = r.need(&cfg.client_id, "clientId")?;
    let listener = std::net::TcpListener::bind(("127.0.0.1", cfg.redirect_port.unwrap_or(0)))
        .context("auth: could not listen on a loopback port for the sign-in redirect")?;
    let port = listener.local_addr()?.port();
    let redirect = match &cfg.redirect_uri {
        Some(u) => r.template(u, "redirectUri")?.0,
        None => format!("http://127.0.0.1:{port}/callback"),
    };
    let verifier = random_token(48)?;
    let state = random_token(16)?;
    let mut q: Vec<(String, String)> = vec![
        ("response_type".into(), "code".into()),
        ("client_id".into(), client_id),
        ("redirect_uri".into(), redirect.clone()),
        ("state".into(), state.clone()),
    ];
    if let Some(s) = scope(cfg, r)? {
        q.push(("scope".into(), s));
    }
    if let Some(a) = &cfg.audience {
        q.push(("audience".into(), r.template(a, "audience")?.0));
    }
    if cfg.pkce.unwrap_or(true) {
        q.push(("code_challenge".into(), pkce_challenge(&verifier)));
        q.push(("code_challenge_method".into(), "S256".into()));
    }
    for (k, v) in &cfg.auth_params {
        q.push((k.clone(), r.cred(v, &format!("authParams.{k}"))?));
    }
    let sep = if auth_url.contains('?') { '&' } else { '?' };
    let url = format!("{auth_url}{sep}{}", form_encode(&q));
    announce(
        cx,
        serde_json::json!({"event": "open", "url": url, "redirectUri": redirect}),
        &format!("Sign in in your browser:\n  {url}\nWaiting for the redirect to {redirect} …"),
    );
    if cx.interaction == Interaction::Terminal && std::env::var_os("HURL_AUTH_NO_BROWSER").is_none()
    {
        open_browser(&url);
    }
    let code = wait_for_code(&listener, &state, Duration::from_secs(300))?;
    let mut grant = vec![
        ("grant_type", "authorization_code".to_string()),
        ("code", code),
        ("redirect_uri", redirect),
    ];
    if cfg.pkce.unwrap_or(true) {
        grant.push(("code_verifier", verifier));
    }
    token_request(cfg, cx, &grant)
}

fn open_browser(url: &str) {
    let cmd: (&str, Vec<&str>) = if cfg!(target_os = "macos") {
        ("open", vec![url])
    } else if cfg!(windows) {
        ("rundll32", vec!["url.dll,FileProtocolHandler", url])
    } else {
        ("xdg-open", vec![url])
    };
    let _ = std::process::Command::new(cmd.0)
        .args(cmd.1)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn();
}

/// Waits for the provider's redirect and returns the code.
fn wait_for_code(
    listener: &std::net::TcpListener,
    state: &str,
    timeout: Duration,
) -> Result<String> {
    let deadline = std::time::Instant::now() + timeout;
    listener.set_nonblocking(true)?;
    loop {
        if std::time::Instant::now() > deadline {
            bail!("auth: no sign-in redirect within {}s", timeout.as_secs());
        }
        let mut stream = match listener.accept() {
            Ok((s, _)) => s,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(100));
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        stream.set_nonblocking(false)?;
        stream.set_read_timeout(Some(Duration::from_secs(10)))?;
        let mut line = String::new();
        BufReader::new(&stream).read_line(&mut line)?;
        let target = line.split_whitespace().nth(1).unwrap_or("");
        let query = target.split_once('?').map(|(_, q)| q).unwrap_or("");
        let params: BTreeMap<String, String> = url::form_urlencoded::parse(query.as_bytes())
            .into_owned()
            .collect();
        if params.get("state").map(String::as_str) != Some(state) {
            // Not our redirect (a favicon request, a stale tab, another program): keep
            // waiting. An error counts only with our state, so nothing else can end it.
            let _ = stream.write_all(
                b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
            );
            continue;
        }
        let (ok, msg) = if let Some(err) = params.get("error") {
            (
                false,
                format!(
                    "Sign-in failed: {err} {}",
                    params
                        .get("error_description")
                        .map(String::as_str)
                        .unwrap_or("")
                ),
            )
        } else {
            (
                true,
                "Signed in. You can close this tab and go back to your editor.".into(),
            )
        };
        let page = format!(
            "<!doctype html><meta charset=utf-8><title>Hurl</title><body style=\"font:16px system-ui;margin:3em\"><p>{}</p>",
            html_escape(&msg)
        );
        let _ = write!(
            stream,
            "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{page}",
            page.len()
        );
        if !ok {
            bail!("auth: {msg}");
        }
        return params
            .get("code")
            .cloned()
            .context("auth: the redirect had no code");
    }
}

fn html_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Device authorization (RFC 8628): show a code, poll until the person has signed in.
fn device_code(cfg: &AuthConfig, cx: &AuthContext) -> Result<TokenState> {
    let r = &cx.resolver;
    let url = url_of(&cfg.device_authorization_url, r, "deviceAuthorizationUrl")?;
    let mut form: Vec<(String, String)> = Vec::new();
    if let Some(s) = scope(cfg, r)? {
        form.push(("scope".into(), s));
    }
    if let Some(a) = &cfg.audience {
        form.push(("audience".into(), r.template(a, "audience")?.0));
    }
    let mut headers = vec![("Accept".to_string(), "application/json".to_string())];
    client_auth(cfg, r, &mut form, &mut headers)?;
    let (status, body) = post_form(&url, &form, &headers, &cx.http)?;
    let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
    let device = v["device_code"]
        .as_str()
        .with_context(|| {
            format!("auth: the device authorization request to {url} failed (HTTP {status})")
        })?
        .to_string();
    let user_code = v["user_code"].as_str().unwrap_or("").to_string();
    let verify = v["verification_uri_complete"]
        .as_str()
        .or(v["verification_uri"].as_str())
        .or(v["verification_url"].as_str())
        .unwrap_or("")
        .to_string();
    // A provider can't make this wait for ever, or poll in a busy loop.
    let mut interval = v["interval"].as_u64().unwrap_or(5).clamp(1, 60);
    let expires = v["expires_in"].as_u64().unwrap_or(600).min(1800);
    announce(
        cx,
        serde_json::json!({"event": "device", "userCode": user_code, "url": verify}),
        &format!("To sign in, open {verify} and enter the code {user_code}"),
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(expires);
    loop {
        if std::time::Instant::now() > deadline {
            bail!("auth: the device code expired before sign-in");
        }
        std::thread::sleep(Duration::from_secs(interval));
        let grant = [
            (
                "grant_type",
                "urn:ietf:params:oauth:grant-type:device_code".to_string(),
            ),
            ("device_code", device.clone()),
        ];
        match token_request(cfg, cx, &grant) {
            Ok(t) => return Ok(t),
            Err(e) => {
                let msg = format!("{e:#}");
                if msg.contains("authorization_pending") {
                    continue;
                }
                if msg.contains("slow_down") {
                    interval = (interval + 5).min(60);
                    continue;
                }
                return Err(e);
            }
        }
    }
}

// ============================================================================
// JWT
// ============================================================================

/// Signs a JWT from the settings' claims. Returns it and its expiry (unix seconds).
pub fn sign_jwt(cfg: &AuthConfig, r: &Resolver) -> Result<(String, u64)> {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
    let alg = cfg.algorithm.as_deref().unwrap_or("HS256");
    let key = r.need(&cfg.secret, "secret")?;
    let now = now();
    let exp = now + cfg.expires_in.unwrap_or(300);
    let mut claims = serde_json::Map::new();
    claims.insert("iat".into(), now.into());
    claims.insert("exp".into(), exp.into());
    for (k, v) in &cfg.claims {
        let v = match v {
            Value::String(s) => Value::String(r.template(s, &format!("claims.{k}"))?.0),
            other => other.clone(),
        };
        claims.insert(k.clone(), v);
    }
    let exp = claims.get("exp").and_then(Value::as_u64).unwrap_or(exp);
    let mut header = serde_json::json!({"alg": alg, "typ": "JWT"});
    if let Some(kid) = &cfg.key_id {
        header["kid"] = Value::String(kid.clone());
    }
    let input = format!(
        "{}.{}",
        B64.encode(header.to_string()),
        B64.encode(Value::Object(claims).to_string())
    );
    let sig = sign(alg, &key, input.as_bytes())?;
    Ok((format!("{input}.{}", B64.encode(sig)), exp))
}

fn sign(alg: &str, key: &str, data: &[u8]) -> Result<Vec<u8>> {
    use hmac::{Hmac, Mac};
    macro_rules! hs {
        ($h:ty) => {{
            let mut m = <Hmac<$h> as Mac>::new_from_slice(key.as_bytes())
                .map_err(|e| anyhow::anyhow!("auth jwt: bad key: {e}"))?;
            m.update(data);
            Ok(m.finalize().into_bytes().to_vec())
        }};
    }
    macro_rules! rs {
        ($h:ty) => {{
            use rsa::pkcs1::DecodeRsaPrivateKey;
            use rsa::pkcs8::DecodePrivateKey;
            use rsa::signature::{SignatureEncoding, Signer};
            let pem = if key.contains("-----BEGIN") {
                key.to_string()
            } else {
                fs::read_to_string(key)
                    .with_context(|| format!("auth jwt: reading the private key {key}"))?
            };
            let k = rsa::RsaPrivateKey::from_pkcs8_pem(&pem)
                .or_else(|_| rsa::RsaPrivateKey::from_pkcs1_pem(&pem))
                .context("auth jwt: the key is not an RSA private key in PEM (PKCS#8 or PKCS#1)")?;
            let signer = rsa::pkcs1v15::SigningKey::<$h>::new(k);
            Ok(signer.sign(data).to_vec())
        }};
    }
    match alg {
        "HS256" => hs!(sha2::Sha256),
        "HS384" => hs!(sha2::Sha384),
        "HS512" => hs!(sha2::Sha512),
        "RS256" => rs!(sha2::Sha256),
        "RS384" => rs!(sha2::Sha384),
        "RS512" => rs!(sha2::Sha512),
        other => {
            bail!("auth jwt: algorithm {other:?} is not supported (HS256/384/512, RS256/384/512)")
        }
    }
}

/// The header and claims of a JWT, without checking its signature. `None` if `token` is
/// not a JWT (an opaque token).
pub fn decode_jwt(token: &str) -> Option<Value> {
    use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
    let mut parts = token.split('.');
    let (h, c) = (parts.next()?, parts.next()?);
    parts.next()?;
    let dec = |s: &str| -> Option<Value> {
        serde_json::from_slice(&B64.decode(s.trim_end_matches('=')).ok()?).ok()
    };
    Some(serde_json::json!({"header": dec(h)?, "claims": dec(c)?}))
}

// ============================================================================
// Status
// ============================================================================

/// What the editor shows: method, where it is set, and the token's state. Reads the
/// cache only; never fetches.
pub fn status(cfg: Option<&AuthConfig>, cx: &AuthContext, defined_in: Option<&Path>) -> Value {
    let Some(cfg) = cfg else {
        return serde_json::json!({"method": "none", "state": "none"});
    };
    let mut out = serde_json::json!({
        "method": cfg.method(),
        "definedIn": defined_in.map(|p| p.display().to_string()),
        "profile": cx.profile,
    });
    if cfg.method() == "oauth2" {
        out["flow"] = cfg.flow().into();
        let path = cache_file(cfg, &cx.resolver, &cx.cache_root);
        let t = read_cached(&path);
        let now = now();
        let state = match &t {
            None => "signedOut",
            Some(t) if t.valid(now) => "valid",
            Some(t) if t.refresh_token.is_some() => "refreshable",
            Some(_) => "expired",
        };
        out["state"] = state.into();
        out["interactive"] = matches!(cfg.flow(), "authorizationCode" | "deviceCode").into();
        if let Some(t) = t {
            out["expiresAt"] = t.expires_at.into();
            out["obtainedAt"] = t.obtained_at.into();
            out["scope"] = t.scope.clone().into();
            out["hasRefreshToken"] = t.refresh_token.is_some().into();
            out["claims"] = decode_jwt(&t.access_token)
                .map(|j| j["claims"].clone())
                .unwrap_or(Value::Null);
        }
    } else {
        out["state"] = "configured".into();
    }
    out
}

// ============================================================================
// Loading from settings
// ============================================================================

/// The `auth` block that applies to `root` with `profile`, and the settings file that
/// set its method. Levels and the profile lay over each other, nearest winning.
pub fn load(root: &Path, profile: Option<&str>) -> Result<(Option<AuthConfig>, Option<PathBuf>)> {
    let lv = crate::levels::levels(root);
    let mut merged = Value::Null;
    let mut defined_in = None;
    let mut profiles = serde_json::Map::new();
    let single = || -> Option<PathBuf> {
        // A project with no levels: its own settings.
        let p = root.join(".hurl/settings.json");
        p.is_file().then_some(p)
    };
    let files: Vec<PathBuf> = if lv.is_empty() {
        single().into_iter().collect()
    } else {
        lv.iter().map(|l| l.settings_path()).collect()
    };
    for f in files {
        let Ok(text) = fs::read_to_string(&f) else {
            continue;
        };
        let s: Value = crate::jsonc::parse(&text)
            .map_err(anyhow::Error::msg)
            .with_context(|| format!("Failed to parse JSON config: {}", f.display()))?;
        if let Some(a) = s.get("auth") {
            overlay(&mut merged, a);
            defined_in = Some(f.clone());
        }
        if let Some(p) = s.get("profiles").and_then(Value::as_object) {
            for (k, v) in p {
                crate::levels::merge(profiles.entry(k.clone()).or_insert(Value::Null), v.clone());
            }
        }
    }
    if let Some(p) = profile {
        if let Some(a) = profiles.get(p).and_then(|v| v.get("auth")) {
            overlay(&mut merged, a);
        }
    }
    Ok((AuthConfig::from_value(&merged)?, defined_in))
}

/// The folder whose `.hurl/cache/auth/` keeps tokens for `root`: the workspace's top
/// level, so projects that share auth sign in once.
pub fn cache_root(root: &Path) -> PathBuf {
    crate::levels::levels(root)
        .first()
        .map(|l| l.dir.clone())
        .unwrap_or_else(|| root.to_path_buf())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn resolver() -> Resolver {
        let mut vars = BTreeMap::new();
        vars.insert("client_id".into(), "abc".into());
        vars.insert("host".into(), "http://x".into());
        let mut secrets = BTreeMap::new();
        secrets.insert("pw".into(), "s3cret".into());
        Resolver::new(vars, secrets)
    }

    fn cfg(v: Value) -> AuthConfig {
        AuthConfig::from_value(&v).unwrap().unwrap()
    }

    fn cx() -> AuthContext {
        AuthContext {
            resolver: resolver(),
            cache_root: std::env::temp_dir(),
            http: HttpOpts::default(),
            interaction: Interaction::Never,
            profile: None,
            force_refresh: false,
        }
    }

    #[test]
    fn credentials_come_from_variables_secrets_and_env() {
        let r = resolver();
        assert_eq!(
            r.cred(&Cred::Plain("id={{client_id}}".into()), "x")
                .unwrap(),
            "id=abc"
        );
        assert_eq!(
            r.cred(
                &Cred::Secret {
                    secret: "pw".into()
                },
                "x"
            )
            .unwrap(),
            "s3cret"
        );
        std::env::set_var("HURL_AUTH_TEST_ENV", "e");
        assert_eq!(
            r.cred(
                &Cred::Env {
                    env: "HURL_AUTH_TEST_ENV".into()
                },
                "x"
            )
            .unwrap(),
            "e"
        );
        let err = r
            .cred(
                &Cred::Secret {
                    secret: "nope".into(),
                },
                "clientSecret",
            )
            .unwrap_err();
        assert!(format!("{err}").contains("HURL_SECRET_nope"));
        assert!(r.cred(&Cred::Plain("{{missing}}".into()), "x").is_err());
    }

    #[test]
    fn credential_shapes_parse() {
        let c = cfg(serde_json::json!({
            "method": "basic", "username": "u", "password": {"secret": "pw"}
        }));
        assert_eq!(
            c.password,
            Some(Cred::Secret {
                secret: "pw".into()
            })
        );
        assert!(AuthConfig::from_value(&serde_json::json!("none"))
            .unwrap()
            .is_none());
        assert!(
            AuthConfig::from_value(&serde_json::json!({"method": "none"}))
                .unwrap()
                .is_none()
        );
        assert!(AuthConfig::from_value(&serde_json::json!({"method": "kerberos"})).is_err());
        assert!(AuthConfig::from_value(
            &serde_json::json!({"method": "oauth2", "flow": "implicit"})
        )
        .is_err());
    }

    #[test]
    fn basic_uses_hurls_user_and_masks_the_password() {
        let a = prepare(&cfg(serde_json::json!({"method": "basic", "username": "u", "password": {"secret": "pw"}})), &cx()).unwrap();
        assert_eq!(a.args, vec!["--user", "u:s3cret"]);
        assert_eq!(a.secrets.get("hurl_auth_password").unwrap(), "s3cret");
        let d = prepare(
            &cfg(serde_json::json!({"method": "digest", "username": "u", "password": "p"})),
            &cx(),
        )
        .unwrap();
        assert_eq!(d.args, vec!["--digest", "--user", "u:p"]);
        let n = prepare(&cfg(serde_json::json!({"method": "negotiate"})), &cx()).unwrap();
        assert_eq!(n.args, vec!["--negotiate", "--user", ":"]);
    }

    #[test]
    fn bearer_and_api_key_placements() {
        let a = prepare(
            &cfg(serde_json::json!({"method": "bearer", "token": {"secret": "pw"}})),
            &cx(),
        )
        .unwrap();
        assert_eq!(a.args(), vec!["--header", "Authorization: Bearer s3cret"]);
        assert_eq!(a.secrets.get(TOKEN_SECRET).unwrap(), "s3cret");

        let k = prepare(
            &cfg(serde_json::json!({"method": "apiKey", "value": "k1"})),
            &cx(),
        )
        .unwrap();
        assert_eq!(k.args(), vec!["--header", "X-API-Key: k1"]);
        let k = prepare(&cfg(serde_json::json!({"method": "apiKey", "name": "Api-Key", "value": "k1", "apply": {"format": "Key {token}"}})), &cx()).unwrap();
        assert_eq!(k.args(), vec!["--header", "Api-Key: Key k1"]);
        let q = prepare(&cfg(serde_json::json!({"method": "apiKey", "in": "query", "name": "key", "value": "k1"})), &cx()).unwrap();
        assert!(q.args().is_empty());
        assert_eq!(
            q.entry_query(&RequestAuth::default()),
            Some(("key".into(), "{{hurl_auth_token}}".into()))
        );
        assert!(q.per_request("GET http://x\n"));
    }

    #[test]
    fn a_request_keeps_its_own_credentials_or_turns_auth_off() {
        let a = prepare(
            &cfg(serde_json::json!({"method": "bearer", "token": "t"})),
            &cx(),
        )
        .unwrap();
        let file = "GET http://x/a\n\n# @auth none\nGET http://x/b\n\nGET http://x/c\nauthorization: Bearer mine\n\nGET http://x/d\n[BasicAuth]\nu: p\n";
        let reqs = requests(file);
        assert_eq!(reqs.len(), 4);
        assert!(!reqs[0].off && reqs[1].off);
        assert_eq!(
            a.entry_args(&reqs[0]),
            vec!["--header", "Authorization: Bearer t"]
        );
        assert!(a.entry_args(&reqs[1]).is_empty());
        assert!(a.entry_args(&reqs[2]).is_empty());
        assert!(a.entry_args(&reqs[3]).is_empty());
        assert!(a.per_request(file));
        assert!(!a.per_request("GET http://x/a\n\nGET http://x/b\n"));
        // A key already in the URL or a [Query] section is the request's own.
        let r = requests("GET http://x/a?k=own&z=1\n\nGET http://x/b\n[Query]\nk: own\n");
        assert_eq!(r[0].query, vec!["k", "z"]);
        assert_eq!(r[1].query, vec!["k"]);
    }

    #[test]
    fn aws_sigv4_uses_hurls_option() {
        let a = prepare(
            &cfg(serde_json::json!({
                "method": "awsSigv4", "region": "eu-west-1", "service": "execute-api",
                "accessKeyId": "AK", "secretAccessKey": {"secret": "pw"}, "sessionToken": "ST"
            })),
            &cx(),
        )
        .unwrap();
        assert_eq!(
            a.args,
            vec![
                "--aws-sigv4",
                "aws:amz:eu-west-1:execute-api",
                "--user",
                "AK:s3cret"
            ]
        );
        assert_eq!(a.header, Some(("X-Amz-Security-Token".into(), "ST".into())));
    }

    #[test]
    fn mtls_writes_pem_text_to_a_private_file() {
        let a = prepare(&cfg(serde_json::json!({
            "method": "mtls",
            "certificate": {"cert": "-----BEGIN CERTIFICATE-----\nx\n", "key": "/k.pem", "password": "pp"}
        })), &cx()).unwrap();
        assert_eq!(a.args[0], "--cert");
        assert!(a.args[1].ends_with(".pem:pp"));
        assert_eq!(&a.args[2..], ["--key", "/k.pem"]);
        assert_eq!(a.temp_files.len(), 1);
        // A request with its own Authorization still sends the certificate.
        let own = RequestAuth {
            headers: vec!["Authorization".into()],
            ..Default::default()
        };
        assert_eq!(a.entry_args(&own).len(), 4);
    }

    #[test]
    fn hs256_jwt_matches_a_known_signature() {
        // From jwt.io: header {"alg":"HS256","typ":"JWT"}.
        let sig = sign("HS256", "your-256-bit-secret", b"eyJhbGciOiJIUzI1NiIsInR5cCI6IkpXVCJ9.eyJzdWIiOiIxMjM0NTY3ODkwIiwibmFtZSI6IkpvaG4gRG9lIiwiaWF0IjoxNTE2MjM5MDIyfQ").unwrap();
        assert_eq!(
            base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(sig),
            "SflKxwRJSMeKKF2QT4fwpMeJf36POk6yJV_adQssw5c"
        );
        let c = cfg(
            serde_json::json!({"method": "jwt", "secret": {"secret": "pw"}, "claims": {"sub": "{{client_id}}", "aud": "api"}, "keyId": "k1"}),
        );
        let (token, exp) = sign_jwt(&c, &resolver()).unwrap();
        let d = decode_jwt(&token).unwrap();
        assert_eq!(d["header"]["kid"], "k1");
        assert_eq!(d["claims"]["sub"], "abc");
        assert_eq!(d["claims"]["exp"], exp);
        assert!(decode_jwt("opaque-token").is_none());
    }

    #[test]
    fn rs256_jwt_signs_with_a_pem_key() {
        use rsa::pkcs8::EncodePrivateKey;
        let mut rng = rsa::rand_core::OsRng;
        let key = rsa::RsaPrivateKey::new(&mut rng, 1024).unwrap();
        let pem = key
            .to_pkcs8_pem(rsa::pkcs8::LineEnding::LF)
            .unwrap()
            .to_string();
        let sig = sign("RS256", &pem, b"data").unwrap();
        assert_eq!(sig.len(), 128);
        assert!(sign("ES256", &pem, b"data").is_err());
    }

    #[test]
    fn pkce_challenge_is_base64url_sha256() {
        // BASE64URL(SHA256(verifier)) without padding, as computed by Python's hashlib.
        assert_eq!(
            pkce_challenge("dBjftJeZ4CVP-mJ0kZD2ZFHbzX8RV7_mR7TnkXyU8"),
            "8i7X9W5Vr0Plokgvp9dg5o8BRYRpIQGhJhNwm1DEVtY"
        );
    }

    #[test]
    fn profiles_and_levels_lay_over_each_other() {
        let mut base = serde_json::json!({"method": "oauth2", "clientId": "a", "scopes": ["x"]});
        overlay(&mut base, &serde_json::json!({"clientId": "b"}));
        assert_eq!(base["clientId"], "b");
        assert_eq!(base["method"], "oauth2");
        overlay(
            &mut base,
            &serde_json::json!({"method": "apiKey", "value": "k"}),
        );
        assert!(base.get("clientId").is_none());
        overlay(&mut base, &serde_json::json!("none"));
        assert!(AuthConfig::from_value(&base).unwrap().is_none());
    }

    #[test]
    fn token_state_expiry() {
        let t = TokenState {
            access_token: "a".into(),
            expires_at: Some(1000),
            ..Default::default()
        };
        assert!(t.valid(100));
        assert!(!t.valid(950));
        let forever = TokenState {
            access_token: "a".into(),
            ..Default::default()
        };
        assert!(forever.valid(u64::MAX - 100));
    }

    #[test]
    fn token_errors_name_the_provider_error() {
        let e = parse_token_response(
            400,
            r#"{"error":"invalid_client","error_description":"bad secret"}"#,
            "http://p/token",
        )
        .unwrap_err();
        assert!(format!("{e}").contains("invalid_client bad secret"));
        let t = parse_token_response(
            200,
            r#"{"access_token":"x","expires_in":"60","refresh_token":"r"}"#,
            "u",
        )
        .unwrap();
        assert_eq!(t.refresh_token.as_deref(), Some("r"));
        assert!(t.expires_at.unwrap() >= now() + 59);
    }

    #[test]
    fn auth_directive_reads_the_comment_block() {
        let lines = vec!["# @name x", "# @auth none", "GET http://x"];
        assert_eq!(auth_directive(&lines, 3).as_deref(), Some("none"));
        let lines = vec!["# @authority", "GET http://x"];
        assert_eq!(auth_directive(&lines, 2), None);
    }
}
