//! `hurl-tools cookies`: the cookies kept between runs (`.hurl/cache/cookies.txt`, or
//! `cookies.<profile>.txt` for a profile), with what set each one, to list, set and delete. The editors' cookie views use it too.

use std::io::Read;
use std::path::{Path, PathBuf};

use anyhow::{bail, Context, Result};
use hurl_runner::cookie_jar::{self, JarCookie};
use hurl_runner::cookie_jar_file;
use hurl_runner::runlog::{self, By};

#[derive(clap::Subcommand, Debug)]
pub enum Action {
    /// List the cookies, with what set each one (the default)
    List,
    /// Add a cookie, or change the one with the same name, domain and path
    Set {
        /// Host the cookie is sent to, e.g. api.example.com
        domain: String,
        name: String,
        /// The value; `-` reads it from stdin
        #[arg(allow_hyphen_values = true)]
        value: String,
        /// Path the cookie is sent to (default: the changed cookie's, else /)
        #[arg(long)]
        path: Option<String>,
        /// Also send it to subdomains of the domain
        #[arg(long)]
        subdomains: bool,
        /// Send it over HTTPS only
        #[arg(long)]
        secure: bool,
        /// Mark it HttpOnly
        #[arg(long)]
        http_only: bool,
        /// Unix time in seconds when it ends; 0 for a session cookie
        #[arg(long)]
        expires: Option<i64>,
    },
    /// Delete the cookies with a name
    Delete {
        name: String,
        /// Only the one of this domain
        #[arg(long)]
        domain: Option<String>,
        /// Only the one with this path
        #[arg(long)]
        path: Option<String>,
    },
    /// Delete every cookie
    Clear {
        /// Only those of this domain
        #[arg(long)]
        domain: Option<String>,
    },
}

/// The folder whose jar to use: `root`, else the nearest one with `.hurl/`.
fn project(root: Option<PathBuf>) -> Result<PathBuf> {
    if let Some(root) = root {
        return Ok(root);
    }
    let here = std::env::current_dir()?;
    Ok(here
        .ancestors()
        .find(|d| d.join(".hurl").is_dir())
        .unwrap_or(&here)
        .to_path_buf())
}

fn same_domain(a: &str, b: &str) -> bool {
    a.trim_start_matches('.')
        .eq_ignore_ascii_case(b.trim_start_matches('.'))
}

/// Whether a cookie is of `domain`. `.example.com` and `example.com` are the same to a person,
/// unless the jar has both: then the way it is written tells them apart.
fn of_domain<'a>(cookies: &[JarCookie], domain: &'a str) -> impl Fn(&JarCookie) -> bool + 'a {
    let exact = cookies
        .iter()
        .any(|c| c.domain.eq_ignore_ascii_case(domain));
    move |c| {
        if exact {
            c.domain.eq_ignore_ascii_case(domain)
        } else {
            same_domain(&c.domain, domain)
        }
    }
}

/// A part of a cookie must fit on its line of the jar and in a `Cookie` header.
fn checked(what: &str, text: &str, or: &str) -> Result<()> {
    if let Some(c) = text.chars().find(|c| c.is_control() || or.contains(*c)) {
        bail!("a cookie's {what} can't contain {c:?}");
    }
    Ok(())
}

pub fn run(
    action: Option<Action>,
    root: Option<PathBuf>,
    profile: Option<String>,
    json: bool,
) -> Result<()> {
    let root = project(root)?;
    let profile = profile.as_deref().filter(|p| !p.is_empty());
    let jar = cookie_jar_file(&root, profile);
    let changed = match action.unwrap_or(Action::List) {
        Action::List => return list(&root, profile, &jar, json),
        Action::Set {
            domain,
            name,
            value,
            path,
            subdomains,
            secure,
            http_only,
            expires,
        } => {
            let value = if value == "-" {
                let mut text = String::new();
                std::io::stdin().read_to_string(&mut text)?;
                text.trim_end_matches(['\r', '\n']).to_string()
            } else {
                value
            };
            if name.is_empty() || domain.trim_start_matches('.').is_empty() {
                bail!("a cookie needs a domain and a name");
            }
            checked("name", &name, "=; ")?;
            checked("value", &value, ";")?;
            checked("domain", &domain, "/:;# ")?;
            checked("path", path.as_deref().unwrap_or("/"), ";")?;
            if path.as_deref().is_some_and(|p| !p.starts_with('/')) {
                bail!("a cookie's path starts with /");
            }
            cookie_jar::edit(&jar, |cookies| {
                let named: Vec<_> = cookies.iter().filter(|c| c.name == name).cloned().collect();
                let here = of_domain(&named, &domain);
                let found = cookies.iter_mut().find(|c| {
                    c.name == name && here(c) && path.as_deref().is_none_or(|p| c.path == p)
                });
                match found {
                    // What was not given stays as the server set it.
                    Some(c) => {
                        c.value = value;
                        c.include_subdomains |= subdomains;
                        c.secure |= secure;
                        c.http_only |= http_only;
                        c.expires = expires.unwrap_or(c.expires);
                    }
                    None => cookies.push(JarCookie {
                        include_subdomains: subdomains || domain.starts_with('.'),
                        domain: domain.clone(),
                        path: path.unwrap_or_else(|| "/".into()),
                        secure,
                        http_only,
                        expires: expires.unwrap_or(0),
                        name: name.clone(),
                        value,
                    }),
                }
            })?;
            runlog::cookie_set(&domain, &name, By::hand());
            1
        }
        Action::Delete { name, domain, path } => {
            let named: Vec<_> = cookie_jar::read(&jar)
                .into_iter()
                .filter(|c| c.name == name)
                .collect();
            let here = domain.as_deref().map(|d| of_domain(&named, d));
            remove(&jar, |c| {
                c.name == name
                    && here.as_ref().is_none_or(|here| here(c))
                    && path.as_deref().is_none_or(|p| c.path == p)
            })?
        }
        Action::Clear { domain } => remove(&jar, |c| {
            domain.as_deref().is_none_or(|d| same_domain(&c.domain, d))
        })?,
    };
    if jar.exists() {
        runlog::save_origins(&jar).context("could not note what set the cookies")?;
    }
    if json {
        return list(&root, profile, &jar, true);
    }
    println!(
        "{changed} cookie{} changed",
        if changed == 1 { "" } else { "s" }
    );
    Ok(())
}

/// Deletes the cookies that `gone` picks and says how many.
fn remove(jar: &Path, gone: impl Fn(&JarCookie) -> bool) -> Result<usize> {
    if !jar.exists() {
        return Ok(0);
    }
    let mut n = 0;
    cookie_jar::edit(jar, |cookies| {
        let before = cookies.len();
        cookies.retain(|c| !gone(c));
        n = before - cookies.len();
    })?;
    Ok(n)
}

fn list(root: &Path, profile: Option<&str>, jar: &Path, json: bool) -> Result<()> {
    let cookies = cookie_jar::read(jar);
    let origins = runlog::origins(jar);
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64);
    let by = |c: &JarCookie| {
        let domain = c.domain.trim_start_matches('.').to_ascii_lowercase();
        origins.get(&(domain, c.name.clone()))
    };
    let expired = |c: &JarCookie| c.expires != 0 && c.expires < now;
    if json {
        let list: Vec<_> = cookies
            .iter()
            .map(|c| {
                let mut v = serde_json::to_value(c).unwrap_or_default();
                v["expired"] = expired(c).into();
                if let Some(by) = by(c) {
                    v["by"] = serde_json::to_value(by).unwrap_or_default();
                }
                v
            })
            .collect();
        println!(
            "{}",
            serde_json::json!({ "version": 1, "root": root, "profile": profile, "cookies": list })
        );
        return Ok(());
    }
    if cookies.is_empty() {
        println!("No cookies in {}.", jar.display());
    }
    let mut cookies = cookies;
    cookies.sort_by(|a, b| (&a.domain, &a.path, &a.name).cmp(&(&b.domain, &b.path, &b.name)));
    let mut domain = None;
    for c in &cookies {
        if domain != Some(&c.domain) {
            println!("{}", c.domain);
            domain = Some(&c.domain);
        }
        let mut notes = Vec::new();
        if c.path != "/" {
            notes.push(format!("path {}", c.path));
        }
        if c.secure {
            notes.push("Secure".into());
        }
        if c.http_only {
            notes.push("HttpOnly".into());
        }
        if expired(c) {
            notes.push("expired".into());
        }
        if let Some(by) = by(c) {
            notes.push(by.to_string());
        }
        let notes = match notes.join(", ") {
            n if n.is_empty() => n,
            n => format!("  ({n})"),
        };
        println!("  {}={}{notes}", c.name, c.value);
    }
    Ok(())
}
