//! `hurl-tools import curl`: cURL command lines to Hurl requests, with hurlfmt (the
//! converter of `hurlfmt --in curl`).

use std::io::Read;
use std::path::Path;

/// Converts the cURL commands in `text` (one per line, `\` continues a line; a leading
/// `$ ` prompt is ignored) to Hurl.
pub fn curl_to_hurl(text: &str) -> Result<String, String> {
    let text = text
        .lines()
        .map(|l| l.trim_start().strip_prefix("$ ").unwrap_or(l))
        .collect::<Vec<_>>()
        .join("\n");
    let text = text.trim();
    if text.is_empty() {
        return Err("No cURL command to import.".to_string());
    }
    let logical = text.replace("\\\r\n", "").replace("\\\n", "");
    for (i, line) in logical.lines().filter(|l| !l.trim().is_empty()).enumerate() {
        let line = line.trim();
        if !(line.starts_with("curl ") || line.starts_with("curl.exe ")) {
            let head: String = line.chars().take(40).collect();
            return Err(format!("Line {}: not a cURL command: {head}", i + 1));
        }
    }
    match hurlfmt::curl::parse(text) {
        Ok(hurl) => Ok(hurl),
        Err(first) => {
            // Retry without the flags that only affect curl's own output.
            let cleaned = strip_noise(text);
            if cleaned != text {
                if let Ok(hurl) = hurlfmt::curl::parse(&cleaned) {
                    return Ok(hurl);
                }
            }
            Err(first)
        }
    }
}

/// Drops flags that only shape curl's own output ([`NOISE_WORDS`]), outside quotes: hurlfmt
/// refuses flags it doesn't know.
fn strip_noise(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut quote: Option<char> = None;
    let mut chunk = String::new();
    let flush = |chunk: &mut String, out: &mut String| {
        let mut words = Vec::new();
        for w in chunk.split(' ') {
            if !NOISE_WORDS.contains(&w) {
                words.push(w);
            }
        }
        out.push_str(&words.join(" "));
        chunk.clear();
    };
    for c in text.chars() {
        match quote {
            Some(q) => {
                out.push(c);
                if c == q {
                    quote = None;
                }
            }
            None if c == '\'' || c == '"' => {
                flush(&mut chunk, &mut out);
                out.push(c);
                quote = Some(c);
            }
            None => chunk.push(c),
        }
    }
    flush(&mut chunk, &mut out);
    out
}

const NOISE_WORDS: &[&str] = &[
    "-s",
    "-S",
    "-sS",
    "-Ss",
    "--silent",
    "--show-error",
    "-i",
    "--include",
    "-g",
    "--globoff",
    "-f",
    "--fail",
    "--fail-with-body",
    "--no-progress-meter",
];

/// `hurl-tools import curl [FILE]`: reads FILE (or stdin for `-` or none), prints Hurl.
pub fn run(file: Option<&Path>) -> anyhow::Result<()> {
    let mut text = String::new();
    match file {
        Some(p) if p != Path::new("-") => text = std::fs::read_to_string(p)?,
        _ => {
            std::io::stdin().read_to_string(&mut text)?;
        }
    }
    match curl_to_hurl(&text) {
        Ok(hurl) => {
            print!("{hurl}");
            Ok(())
        }
        Err(e) => anyhow::bail!("{e}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_a_browser_copy_as_curl() {
        let curl = r#"curl 'https://api.example.com/users?page=2' \
  -H 'accept: application/json' \
  -H 'authorization: Bearer abc' \
  -b 'session=xyz' \
  --data-raw '{"name":"Ada -s"}' \
  --compressed -sS"#;
        let hurl = curl_to_hurl(curl).unwrap();
        assert!(
            hurl.starts_with("POST https://api.example.com/users"),
            "{hurl}"
        );
        assert!(hurl.contains("accept: application/json"), "{hurl}");
        assert!(hurl.contains("Ada -s"), "quoted text kept: {hurl}");
        assert!(hurl.contains("compressed: true"), "{hurl}");
        // The result is a Hurl file Hurl parses.
        hurl_core::parser::parse_hurl_file(&hurl).unwrap();
    }

    #[test]
    fn several_commands_and_prompts() {
        let hurl =
            curl_to_hurl("$ curl https://a.example/x\n$ curl -X DELETE https://a.example/y\n")
                .unwrap();
        assert!(hurl.contains("GET https://a.example/x"));
        assert!(hurl.contains("DELETE https://a.example/y"));
    }

    #[test]
    fn refuses_with_hurlfmts_reason() {
        assert!(curl_to_hurl("").is_err());
        let e = curl_to_hurl("curl --bogus-flag https://x").unwrap_err();
        assert!(e.contains("line 1"), "{e}");
        assert!(curl_to_hurl("wget https://x").is_err());
    }
}
