//! The Netscape cookie file Hurl reads (`--cookie`) and writes (`--cookie-jar`).
//!
//! One cookie per line, tab-separated: domain, include subdomains, path, secure, expires
//! (Unix seconds, 0 for a session cookie), name, value. `#HttpOnly_` before the domain
//! marks an HttpOnly cookie; other lines starting with `#` are comments.

use std::path::Path;

use hurl_script::{CookieEdit, JarCookie};

const HTTP_ONLY: &str = "#HttpOnly_";
const HEADER: &str = "# Netscape HTTP Cookie File\n";

pub fn parse(text: &str) -> Vec<JarCookie> {
    text.lines()
        .filter_map(|line| {
            let (http_only, line) = match line.strip_prefix(HTTP_ONLY) {
                Some(rest) => (true, rest),
                None if line.starts_with('#') || line.trim().is_empty() => return None,
                None => (false, line),
            };
            let f: Vec<&str> = line.split('\t').collect();
            if f.len() < 7 {
                return None;
            }
            Some(JarCookie {
                domain: f[0].to_string(),
                include_subdomains: f[1].eq_ignore_ascii_case("TRUE"),
                path: f[2].to_string(),
                secure: f[3].eq_ignore_ascii_case("TRUE"),
                http_only,
                expires: f[4].parse().unwrap_or(0),
                name: f[5].to_string(),
                value: f[6..].join("\t"),
            })
        })
        .collect()
}

pub fn serialize(cookies: &[JarCookie]) -> String {
    let flag = |b: bool| if b { "TRUE" } else { "FALSE" };
    let mut out = String::from(HEADER);
    for c in cookies {
        out.push_str(&format!(
            "{}{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
            if c.http_only { HTTP_ONLY } else { "" },
            c.domain,
            flag(c.include_subdomains),
            c.path,
            flag(c.secure),
            c.expires,
            c.name,
            c.value
        ));
    }
    out
}

pub fn read(path: &Path) -> Vec<JarCookie> {
    std::fs::read_to_string(path)
        .map(|t| parse(&t))
        .unwrap_or_default()
}

fn same_domain(a: &str, b: &str) -> bool {
    a.trim_start_matches('.')
        .eq_ignore_ascii_case(b.trim_start_matches('.'))
}

/// Applies a hook's changes in order.
pub fn apply(cookies: &mut Vec<JarCookie>, edits: &[CookieEdit]) {
    for e in edits {
        match e {
            CookieEdit::Set { cookie } => {
                match cookies.iter_mut().find(|c| {
                    c.name == cookie.name
                        && same_domain(&c.domain, &cookie.domain)
                        && c.path == cookie.path
                }) {
                    Some(c) => *c = cookie.clone(),
                    None => cookies.push(cookie.clone()),
                }
            }
            CookieEdit::Delete { name, domain } => cookies.retain(|c| {
                !(c.name == *name && domain.as_deref().is_none_or(|d| same_domain(&c.domain, d)))
            }),
            CookieEdit::Clear => cookies.clear(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_hurl_jars() {
        let text = "# Netscape HTTP Cookie File\n127.0.0.1\tFALSE\t/\tFALSE\t0\tsid\tabc\n#HttpOnly_.example.com\tTRUE\t/api\tTRUE\t1999999999\ttoken\ta\tb\n";
        let jar = parse(text);
        assert_eq!(jar.len(), 2);
        assert!(jar[1].http_only && jar[1].secure && jar[1].include_subdomains);
        assert_eq!(jar[1].value, "a\tb");
        assert_eq!(serialize(&jar), text);
    }

    #[test]
    fn applies_edits() {
        let mut jar = parse("x.com\tFALSE\t/\tFALSE\t0\ta\t1\ny.com\tFALSE\t/\tFALSE\t0\ta\t2\n");
        apply(
            &mut jar,
            &[
                CookieEdit::Delete {
                    name: "a".into(),
                    domain: Some(".x.com".into()),
                },
                CookieEdit::Set {
                    cookie: JarCookie {
                        domain: "y.com".into(),
                        path: "/".into(),
                        name: "a".into(),
                        value: "3".into(),
                        ..Default::default()
                    },
                },
            ],
        );
        assert_eq!(jar.len(), 1);
        assert_eq!(jar[0].value, "3");
        apply(&mut jar, &[CookieEdit::Clear]);
        assert!(jar.is_empty());
    }
}
