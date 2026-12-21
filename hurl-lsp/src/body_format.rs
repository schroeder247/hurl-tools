//! Pretty-prints the JSON and XML bodies of a Hurl file when it is formatted. Hurl's own
//! formatter keeps bodies as written; these re-indent them without parsing values, so
//! `{{variables}}` in a JSON body and the order of keys are kept.

use hurl_core::ast::{Body, Bytes, HurlFile};

/// Re-indents JSON text with two spaces. `{{...}}` templates are kept as values. None
/// when the brackets don't balance.
pub fn indent_json(text: &str) -> Option<String> {
    let b = text.as_bytes();
    let mut out = String::with_capacity(text.len() + 64);
    let mut depth: usize = 0;
    let mut i = 0;
    let pad = |out: &mut String, depth: usize| {
        out.push('\n');
        for _ in 0..depth {
            out.push_str("  ");
        }
    };
    while i < b.len() {
        let c = b[i];
        match c {
            b' ' | b'\t' | b'\r' | b'\n' => i += 1,
            b'"' => {
                let start = i;
                i += 1;
                while i < b.len() && b[i] != b'"' {
                    if b[i] == b'\\' {
                        i += 1;
                    }
                    i += 1;
                }
                if i >= b.len() {
                    return None;
                }
                i += 1;
                out.push_str(&text[start..i]);
            }
            b'{' if b.get(i + 1) == Some(&b'{') => {
                let end = text[i..].find("}}")? + i + 2;
                out.push_str(&text[i..end]);
                i = end;
            }
            b'{' | b'[' => {
                // An empty object or array stays `{}` / `[]`.
                let close = if c == b'{' { b'}' } else { b']' };
                let mut j = i + 1;
                while j < b.len() && b[j].is_ascii_whitespace() {
                    j += 1;
                }
                if b.get(j) == Some(&close) {
                    out.push(c as char);
                    out.push(close as char);
                    i = j + 1;
                } else {
                    out.push(c as char);
                    depth += 1;
                    pad(&mut out, depth);
                    i += 1;
                }
            }
            b'}' | b']' => {
                depth = depth.checked_sub(1)?;
                pad(&mut out, depth);
                out.push(c as char);
                i += 1;
            }
            b',' => {
                out.push(',');
                pad(&mut out, depth);
                i += 1;
            }
            b':' => {
                out.push_str(": ");
                i += 1;
            }
            _ => {
                let start = i;
                while i < b.len() && !b" \t\r\n,:{}[]\"".contains(&b[i]) {
                    i += 1;
                }
                if i == start {
                    return None;
                }
                out.push_str(&text[start..i]);
            }
        }
    }
    (depth == 0).then_some(out)
}

/// Indents well-formed-looking XML; None when the tags don't balance.
pub fn indent_xml(xml: &str) -> Option<String> {
    let mut tokens: Vec<&str> = Vec::new();
    let s = xml.trim();
    let mut i = 0;
    while i < s.len() {
        let rest = &s[i..];
        let len = if rest.starts_with("<![CDATA[") {
            rest.find("]]>")? + 3
        } else if rest.starts_with("<!--") {
            rest.find("-->")? + 3
        } else if rest.starts_with('<') {
            rest.find('>')? + 1
        } else {
            rest.find('<').unwrap_or(rest.len())
        };
        tokens.push(&rest[..len]);
        i += len;
    }
    let mut out: Vec<String> = Vec::new();
    let mut depth: i32 = 0;
    let pad = |d: i32| "  ".repeat(d.max(0) as usize);
    let mut k = 0;
    while k < tokens.len() {
        let t = tokens[k];
        if t.starts_with("</") {
            depth -= 1;
            out.push(format!("{}{}", pad(depth), t));
        } else if t.starts_with('<')
            && !t.starts_with("<!")
            && !t.starts_with("<?")
            && !t.ends_with("/>")
        {
            // <a>text</a> stays on one line.
            if let (Some(text), Some(close)) = (tokens.get(k + 1), tokens.get(k + 2)) {
                if !text.starts_with('<') && close.starts_with("</") {
                    out.push(format!("{}{}{}{}", pad(depth), t, text.trim(), close));
                    k += 3;
                    continue;
                }
            }
            out.push(format!("{}{}", pad(depth), t));
            depth += 1;
        } else if t.starts_with('<') {
            out.push(format!("{}{}", pad(depth), t));
        } else if !t.trim().is_empty() {
            out.push(format!("{}{}", pad(depth), t.trim()));
        }
        k += 1;
    }
    (depth == 0).then(|| out.join("\n"))
}

/// The byte offset of a 1-based line and (character) column.
fn offset(text: &str, line: usize, column: usize) -> Option<usize> {
    let mut at = 0;
    for (i, l) in text.split_inclusive('\n').enumerate() {
        if i + 1 == line {
            return Some(
                at + l
                    .char_indices()
                    .nth(column.saturating_sub(1))
                    .map(|(b, _)| b)
                    .unwrap_or(l.len()),
            );
        }
        at += l.len();
    }
    (line == text.split_inclusive('\n').count() + 1).then_some(text.len())
}

fn bodies(file: &HurlFile) -> Vec<&Body> {
    let mut out = Vec::new();
    for e in &file.entries {
        if let Some(b) = &e.request.body {
            out.push(b);
        }
        if let Some(b) = e.response.as_ref().and_then(|r| r.body.as_ref()) {
            out.push(b);
        }
    }
    out
}

/// `content` (a formatted Hurl file) with its JSON and XML bodies re-indented.
pub fn format_bodies(content: &str) -> String {
    let Ok(file) = hurl_core::parser::parse_hurl_file(content) else {
        return content.to_string();
    };
    let mut edits: Vec<(usize, usize, String)> = Vec::new();
    for body in bodies(&file) {
        let start = body.space0.source_info.end;
        let end = body.line_terminator0.space0.source_info.start;
        let (Some(from), Some(to)) = (
            offset(content, start.line, start.column),
            offset(content, end.line, end.column),
        ) else {
            continue;
        };
        if from >= to {
            continue;
        }
        let text = &content[from..to];
        let pretty = match &body.value {
            Bytes::Json(_) => indent_json(text),
            Bytes::Xml(_) => indent_xml(text),
            _ => None,
        };
        if let Some(p) = pretty {
            if p != text {
                edits.push((from, to, p));
            }
        }
    }
    let mut out = content.to_string();
    for (from, to, p) in edits.into_iter().rev() {
        out.replace_range(from..to, &p);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn json_bodies_are_indented_keeping_templates_and_key_order() {
        let src = "POST http://x/pets\n{\"name\":\"rex\",\"tags\":[{\"id\":{{id}}}],\"z\":1,\"a\":{},\"s\":\"a,b:{c}\"}\nHTTP 200\n";
        let out = format_bodies(src);
        assert_eq!(
            out,
            "POST http://x/pets\n{\n  \"name\": \"rex\",\n  \"tags\": [\n    {\n      \"id\": {{id}}\n    }\n  ],\n  \"z\": 1,\n  \"a\": {},\n  \"s\": \"a,b:{c}\"\n}\nHTTP 200\n"
        );
        assert_eq!(format_bodies(&out), out, "formatting twice changes nothing");
    }

    #[test]
    fn xml_bodies_are_indented() {
        let src =
            "POST http://x/soap\n<?xml version=\"1.0\"?><a><b>1</b><c><d/></c></a>\nHTTP 200\n";
        let out = format_bodies(src);
        assert_eq!(
            out,
            "POST http://x/soap\n<?xml version=\"1.0\"?>\n<a>\n  <b>1</b>\n  <c>\n    <d/>\n  </c>\n</a>\nHTTP 200\n"
        );
    }

    #[test]
    fn other_bodies_are_left_alone() {
        let src = "POST http://x\n```\n{\"a\":1}\n```\nHTTP 200\n";
        assert_eq!(format_bodies(src), src);
    }
}
