//! Finds where a variable whose value holds a line break (CR or LF) is used in a request
//! line or a request header. Hurl and libcurl send such a value as is, so it ends the
//! header early and what follows becomes headers of its own (header injection).

use std::collections::BTreeMap;
use std::path::Path;

use serde_json::Value;

use hurl_project::requests::request_lines;

/// One message per (file, line, variable) where a value with a line break would be sent
/// in the request line or a header. `vars` are the values known before the run.
pub fn warnings(file: &Path, content: &str, vars: &BTreeMap<String, Value>) -> Vec<String> {
    let broken: BTreeMap<&str, ()> = vars
        .iter()
        .filter(|(_, v)| v.as_str().is_some_and(|s| s.contains(['\r', '\n'])))
        .map(|(k, _)| (k.as_str(), ()))
        .collect();
    if broken.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut in_request = false;
    let lines: Vec<&str> = content.lines().collect();
    let starts = request_lines(&lines);
    for (i, line) in lines.iter().enumerate() {
        let t = line.trim_start();
        if t.starts_with('#') {
            continue;
        }
        let first = t.split_whitespace().next().unwrap_or("");
        let request_line = starts.binary_search(&i).is_ok();
        if request_line {
            in_request = true;
        } else if t.is_empty()
            || t.starts_with(['[', '{', '<', '`', '"'])
            || first.starts_with("HTTP")
            || !t.contains(':')
        {
            // A section, the body or the response ends the request's headers.
            in_request = false;
        }
        if !in_request {
            continue;
        }
        for name in template_names(t) {
            if broken.contains_key(name) {
                out.push(format!(
                    "{}:{}: {{{{{name}}}}} holds a line break and is used in {}, where the text after the break would be sent as a header of its own; remove the line break from the value",
                    file.display(),
                    i + 1,
                    if request_line { "the request line" } else { "a header" },
                ));
            }
        }
    }
    out
}

/// The variable names of the `{{name}}` / `{{name | filter}}` templates in `line`.
fn template_names(line: &str) -> Vec<&str> {
    let mut names = Vec::new();
    let mut rest = line;
    while let Some(start) = rest.find("{{") {
        let after = &rest[start + 2..];
        let Some(end) = after.find("}}") else { break };
        let inner = after[..end].trim();
        let name = inner
            .split(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
            .next()
            .unwrap_or("");
        if !name.is_empty() {
            names.push(name);
        }
        rest = &after[end + 2..];
    }
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn warns_for_line_breaks_in_headers_and_request_lines_only() {
        let vars: BTreeMap<String, Value> = [
            ("evil".to_string(), json!("x\r\nX-Injected: 1")),
            ("lf".to_string(), json!("a\nb")),
            ("ok".to_string(), json!("fine")),
        ]
        .into();
        let hurl = "GET https://a.test/{{lf}}\nX-Trace: {{ evil }}\nX-Ok: {{ok}}\n# X-Commented: {{evil}}\n\n[Query]\nq: {{evil}}\nHTTP 200\n[Asserts]\nheader \"X\" == \"{{evil}}\"\n\nPOST https://a.test\n{\"v\": \"{{evil}}\"}\n";
        let w = warnings(Path::new("f.hurl"), hurl, &vars);
        assert_eq!(w.len(), 2, "{w:#?}");
        assert!(
            w[0].starts_with("f.hurl:1: {{lf}}") && w[0].contains("request line"),
            "{}",
            w[0]
        );
        assert!(
            w[1].starts_with("f.hurl:2: {{evil}}") && w[1].contains("a header"),
            "{}",
            w[1]
        );
    }

    #[test]
    fn quiet_without_line_breaks() {
        let vars: BTreeMap<String, Value> = [("ok".to_string(), json!("fine"))].into();
        assert!(warnings(Path::new("f.hurl"), "GET {{ok}}\nA: {{ok}}\n", &vars).is_empty());
    }
}
