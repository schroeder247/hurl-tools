//! The `URL` class of hook scripts, on the same WHATWG parser that browsers' rules follow.

use deno_core::url::{form_urlencoded, quirks, Url};
use serde_json::{json, Value};

/// Every part of a URL, as the properties of a JavaScript `URL`.
fn parts(url: &Url) -> Value {
    json!({
        "href": quirks::href(url),
        "origin": quirks::origin(url),
        "protocol": quirks::protocol(url),
        "username": quirks::username(url),
        "password": quirks::password(url),
        "host": quirks::host(url),
        "hostname": quirks::hostname(url),
        "port": quirks::port(url),
        "pathname": quirks::pathname(url),
        "search": quirks::search(url),
        "hash": quirks::hash(url),
    })
}

fn parse(url: &str, base: Option<&str>) -> Option<Url> {
    match base {
        Some(base) => Url::parse(base).ok()?.join(url).ok(),
        None => Url::parse(url).ok(),
    }
}

/// `href` with one part changed. As in browsers, a value the part can't have changes
/// nothing; only an invalid `href` is an error (`None`).
fn set(href: &str, part: &str, value: &str) -> Option<Url> {
    let mut url = Url::parse(href).ok()?;
    let _ = match part {
        "href" => return Url::parse(value).ok(),
        "protocol" => quirks::set_protocol(&mut url, value),
        "username" => quirks::set_username(&mut url, value),
        "password" => quirks::set_password(&mut url, value),
        "host" => quirks::set_host(&mut url, value),
        "hostname" => quirks::set_hostname(&mut url, value),
        "port" => quirks::set_port(&mut url, value),
        "pathname" => {
            quirks::set_pathname(&mut url, value);
            Ok(())
        }
        "search" => {
            quirks::set_search(&mut url, value);
            Ok(())
        }
        "hash" => {
            quirks::set_hash(&mut url, value);
            Ok(())
        }
        _ => Ok(()),
    };
    Some(url)
}

/// The parts of `url` (against `base` when it is relative) as JSON; empty when invalid.
#[deno_core::op2]
#[string]
pub fn op_hurl_url_parse(#[string] url: String, #[string] base: Option<String>) -> String {
    parse(&url, base.as_deref()).map_or_else(String::new, |u| parts(&u).to_string())
}

/// The parts of `href` after setting one of them; empty when the result is invalid.
#[deno_core::op2]
#[string]
pub fn op_hurl_url_set(
    #[string] href: String,
    #[string] part: String,
    #[string] value: String,
) -> String {
    set(&href, &part, &value).map_or_else(String::new, |u| parts(&u).to_string())
}

/// The name/value pairs of a query string (without its `?`), as a JSON list.
#[deno_core::op2]
#[string]
pub fn op_hurl_query_parse(#[string] query: String) -> String {
    let pairs: Vec<_> = form_urlencoded::parse(query.as_bytes()).collect();
    json!(pairs).to_string()
}

/// A query string of name/value pairs, given as a JSON list.
#[deno_core::op2]
#[string]
pub fn op_hurl_query_encode(#[string] pairs: String) -> String {
    let pairs: Vec<(String, String)> = serde_json::from_str(&pairs).unwrap_or_default();
    form_urlencoded::Serializer::new(String::new())
        .extend_pairs(pairs)
        .finish()
}
