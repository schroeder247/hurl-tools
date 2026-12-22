//! The Netscape cookie file Hurl reads (`--cookie`) and writes (`--cookie-jar`).
//!
//! One cookie per line, tab-separated: domain, include subdomains, path, secure, expires
//! (Unix seconds, 0 for a session cookie), name, value. `#HttpOnly_` before the domain
//! marks an HttpOnly cookie; other lines starting with `#` are comments.

use std::path::Path;

use hurl_script::CookieEdit;
pub use hurl_script::JarCookie;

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

/// Leaves out cookies whose value Hurl redacted when it wrote the jar: sent like that they
/// would only fail.
pub fn without_redacted(mut cookies: Vec<JarCookie>) -> Vec<JarCookie> {
    cookies.retain(|c| !c.value.contains("***"));
    cookies
}

/// The cookies in the file at `path`, none without one. A server may set bytes that are not
/// UTF-8: only that value is changed by it, not the whole jar lost.
pub fn read(path: &Path) -> Vec<JarCookie> {
    use std::io::Read;
    let mut bytes = Vec::new();
    if let Ok(mut file) = std::fs::File::open(path) {
        // Not while another run is writing it: half a jar looks like deleted cookies.
        let _ = file.lock_shared();
        let _ = file.read_to_end(&mut bytes);
    }
    parse(&String::from_utf8_lossy(&bytes))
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

fn same_cookie(a: &JarCookie, b: &JarCookie) -> bool {
    a.name == b.name && a.path == b.path && same_domain(&a.domain, &b.domain)
}

/// What a run changed, applied to `current`: cookies the run set or changed (compared with
/// `before`, the jar as the run started) replace their match in `current`, cookies the run
/// removed are removed, and everything else in `current` stays, including what other runs
/// wrote meanwhile.
pub fn merge_run(
    current: &[JarCookie],
    before: &[JarCookie],
    after: &[JarCookie],
) -> Vec<JarCookie> {
    let mut out = current.to_vec();
    for gone in before
        .iter()
        .filter(|b| !after.iter().any(|a| same_cookie(a, b)))
    {
        out.retain(|c| !same_cookie(c, gone));
    }
    for changed in after.iter().filter(|a| !before.contains(a)) {
        match out.iter_mut().find(|c| same_cookie(c, changed)) {
            Some(c) => *c = changed.clone(),
            None => out.push(changed.clone()),
        }
    }
    out
}

/// Writes a run's cookie changes into the shared jar at `shared` (see [`merge_run`]).
pub fn merge_into(shared: &Path, before: &[JarCookie], after: &[JarCookie]) -> std::io::Result<()> {
    edit(shared, |cookies| {
        *cookies = merge_run(cookies, before, after)
    })
}

/// Changes the shared jar at `shared`. Those who change it at the same time (runs, an
/// editor) take turns through a lock on the file, so none loses the cookies another set.
pub fn edit(shared: &Path, change: impl FnOnce(&mut Vec<JarCookie>)) -> std::io::Result<()> {
    use std::io::{Read, Seek, SeekFrom, Write};
    if let Some(dir) = shared.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(shared)?;
    file.lock()?;
    let mut text = Vec::new();
    file.read_to_end(&mut text)?;
    let mut cookies = parse(&String::from_utf8_lossy(&text));
    change(&mut cookies);
    file.seek(SeekFrom::Start(0))?;
    file.set_len(0)?;
    file.write_all(serialize(&cookies).as_bytes())?;
    file.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_that_is_not_utf8_does_not_hide_the_others() {
        let dir = tempfile::tempdir().unwrap();
        let jar = dir.path().join("cookies.txt");
        let bytes = b"a.test\tFALSE\t/\tFALSE\t0\tbad\t\xff\na.test\tFALSE\t/\tFALSE\t0\tsid\t1\n";
        std::fs::write(&jar, bytes).unwrap();
        assert_eq!(read(&jar).len(), 2);
        edit(&jar, |c| c.retain(|c| c.name != "bad")).unwrap();
        assert_eq!(read(&jar)[0].value, "1");
    }

    #[test]
    fn sixteen_runs_at_once_lose_no_cookie() {
        let dir = tempfile::tempdir().unwrap();
        let shared = dir.path().join("cache/cookies.txt");
        let threads: Vec<_> = (0..16)
            .map(|i| {
                let shared = shared.clone();
                std::thread::spawn(move || {
                    let mine = parse(&format!("h{i}.com\tFALSE\t/\tFALSE\t0\tsid\t{i}\n"));
                    merge_into(&shared, &[], &mine).unwrap()
                })
            })
            .collect();
        threads.into_iter().for_each(|t| t.join().unwrap());
        assert_eq!(read(&shared).len(), 16);
    }

    #[test]
    fn concurrent_runs_keep_each_others_cookies() {
        let start =
            parse("a.com\tFALSE\t/\tFALSE\t0\tsid\told\na.com\tFALSE\t/\tFALSE\t0\tgone\tx\n");
        let dir = tempfile::tempdir().unwrap();
        let shared = dir.path().join("cookies.txt");
        std::fs::write(&shared, serialize(&start)).unwrap();
        // Run 1 logs in to b.com; run 2, started from the same jar, renews sid and logs out of `gone`.
        let run1 = [
            start.clone(),
            parse("b.com\tFALSE\t/\tFALSE\t0\ttoken\tt1\n"),
        ]
        .concat();
        let run2 = parse("a.com\tFALSE\t/\tFALSE\t0\tsid\tnew\n");
        merge_into(&shared, &start, &run1).unwrap();
        merge_into(&shared, &start, &run2).unwrap();
        let jar = read(&shared);
        let get = |n: &str| jar.iter().find(|c| c.name == n).map(|c| c.value.clone());
        assert_eq!(
            get("token").as_deref(),
            Some("t1"),
            "run 1's login survives run 2"
        );
        assert_eq!(get("sid").as_deref(), Some("new"));
        assert_eq!(get("gone"), None);
        assert_eq!(jar.len(), 2, "{jar:?}");
    }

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
