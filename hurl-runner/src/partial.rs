//! Running some requests of a file that has another, broken one.
//!
//! Hurl parses a whole file before it sends anything, so a request that is half typed
//! would keep every other one from being sent. When a run asks for some requests only
//! (`--at-line`, `--to-line`, `--from-line`) and the file doesn't parse, the broken ones
//! outside that range are replaced by a stand-in that parses. Every line and request keeps
//! its number, and the requests asked for are never changed.

use crate::HTTP_METHODS;
use once_cell::sync::Lazy;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

/// What stands in for a broken request. It is outside the range, so it is never sent.
const STAND_IN: &str = "GET http://left-out.invalid";

/// The text a run uses for a file in place of what is on disk, by path.
static TEXTS: Lazy<Mutex<HashMap<PathBuf, String>>> = Lazy::new(Mutex::default);

/// Uses `text` for `file` from now on.
pub(crate) fn use_text(file: &Path, text: String) {
    if let Ok(mut texts) = TEXTS.lock() {
        texts.insert(file.to_path_buf(), text);
    }
}

/// The text to run in place of `file`'s own, if there is one.
pub(crate) fn text_of(file: &Path) -> Option<String> {
    TEXTS.lock().ok()?.get(file).cloned()
}

/// Reads `file` as this run sees it.
pub(crate) fn read(file: &Path) -> std::io::Result<String> {
    text_of(file).map_or_else(|| std::fs::read_to_string(file), Ok)
}

/// A file's text with its broken requests replaced.
#[derive(Debug, PartialEq)]
pub struct Partial {
    pub text: String,
    /// The first line (1-based) of each request that was left out.
    pub left_out: Vec<usize>,
}

/// Lines `start..end` (0-based) that hold one request, or what looks like one.
struct Segment {
    start: usize,
    end: usize,
    /// Its number, when Hurl reads its first line as a request line.
    index: Option<u32>,
}

fn is_url_start(text: &str) -> bool {
    ["http://", "https://", "{{", "/"]
        .iter()
        .any(|p| text.starts_with(p))
}

/// Whether `line` starts a request. Hurl takes any word in capitals as a method, so
/// `GTE http://x` is a request too, and counts.
pub(crate) fn is_request_line(line: &str) -> bool {
    let Some((word, rest)) = line.trim().split_once([' ', '\t']) else {
        return false;
    };
    if !word.bytes().all(|b| b.is_ascii_uppercase()) || word == "HTTP" {
        return false;
    }
    HTTP_METHODS.contains(&word) || is_url_start(rest.trim_start())
}

/// Whether `line` reads as a request line that isn't finished: the start of a method on its
/// own (`PO`), or a method in small letters with its URL (`get {{host}}/x`).
///
/// Kept strict: a line taken for a request of its own is left out, and an assert or a
/// header left out by mistake would let a request pass that shouldn't.
fn is_request_attempt(line: &str) -> bool {
    let line = line.trim();
    match line.split_once([' ', '\t']) {
        None => {
            let word = line.to_ascii_uppercase();
            !word.is_empty() && HTTP_METHODS.iter().any(|m| m.starts_with(&word))
        }
        Some((word, rest)) => {
            ["GET", "POST", "PUT", "PATCH", "DELETE", "HEAD", "OPTIONS"]
                .iter()
                .any(|m| m.eq_ignore_ascii_case(word))
                && is_url_start(rest.trim_start())
        }
    }
}

fn is_comment(line: &str) -> bool {
    line.trim_start().starts_with('#')
}

fn segments(lines: &[&str]) -> Vec<Segment> {
    let mut starts: Vec<(usize, Option<u32>)> = Vec::new();
    let mut fenced = false;
    let mut count = 0;
    for (i, line) in lines.iter().enumerate() {
        if line.trim_start().starts_with("```") {
            fenced = !fenced;
        } else if fenced {
            continue;
        } else if is_request_line(line) {
            count += 1;
            starts.push((i, Some(count)));
        } else if is_request_attempt(line) {
            // On a line of its own: after a blank line, below its comments at most.
            let above = lines[..i].iter().rev().find(|l| !is_comment(l));
            if above.is_none_or(|l| l.trim().is_empty()) {
                starts.push((i, None));
            }
        }
    }
    let ends = starts.iter().skip(1).map(|s| s.0).chain([lines.len()]);
    let ends: Vec<usize> = ends.collect();
    starts
        .iter()
        .zip(ends)
        .map(|(&(start, index), end)| Segment { start, end, index })
        .collect()
}

/// The text to run for requests `from..=to` of `content` (1-based), or `None` when the
/// file parses, or can't be read without changing one of those requests. `at` is the line
/// (1-based) the person pointed at: text there that is no request yet stays, so that the
/// run says what is wrong with it and doesn't send the request above it instead.
pub fn without_broken(content: &str, from: u32, to: u32, at: Option<usize>) -> Option<Partial> {
    let parse = hurl_core::parser::parse_hurl_file;
    if parse(content).is_ok() {
        return None;
    }
    let lines: Vec<&str> = content.lines().collect();
    let segments = segments(&lines);
    let asked = |s: &Segment| s.index.is_some_and(|i| (from..=to).contains(&i));
    let first = segments.iter().position(asked)?;
    let last = segments.iter().rposition(asked)?;

    let mut out: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
    let mut left_out = Vec::new();
    // Comments stay (a `# @name` belongs to the next request), the rest goes.
    let clear = |out: &mut Vec<String>, start: usize, end: usize| {
        for line in &mut out[start..end] {
            if !is_comment(line) {
                line.clear();
            }
        }
    };
    // Text the person pointed at that is no request: the run must stop at it.
    let mut pointed_at = false;
    let before = segments[0].start;
    if parse(&(lines[..before].join("\n") + "\nGET http://x\n")).is_err() {
        if at.is_some_and(|l| l <= before && !is_comment(lines[l.max(1) - 1])) {
            pointed_at = true;
        } else {
            left_out.push(1 + lines.iter().position(|l| !l.trim().is_empty())?);
            clear(&mut out, 0, before);
        }
    }
    for (i, s) in segments.iter().enumerate() {
        if (first..=last).contains(&i) {
            continue;
        }
        if s.index.is_none() {
            if at.is_some_and(|l| (s.start + 1..=s.end).contains(&l)) {
                pointed_at = true;
                continue;
            }
        } else if parse(&(lines[s.start..s.end].join("\n") + "\n")).is_ok() {
            continue;
        }
        left_out.push(s.start + 1);
        clear(&mut out, s.start, s.end);
        if s.index.is_some() {
            out[s.start] = STAND_IN.to_string();
        }
    }
    if left_out.is_empty() {
        return None;
    }
    let text = out.join("\n") + "\n";
    // Each request is still where it was. When one that was asked for is broken too, Hurl's
    // message is about that one.
    if let Ok(file) = parse(&text) {
        let found = file
            .entries
            .iter()
            .map(|e| e.request.url.source_info.start.line - 1);
        let expected = segments.iter().filter(|s| s.index.is_some());
        if pointed_at || !found.eq(expected.map(|s| s.start)) {
            return None;
        }
    }
    Some(Partial { text, left_out })
}

/// What a run says about the requests it left out of `file`.
pub(crate) fn note(file: &Path, left_out: &[usize]) -> String {
    let file = file.display();
    match left_out {
        [line] => format!("note: {file}:{line} has a syntax error and was left out"),
        lines => {
            let lines: Vec<String> = lines.iter().map(|l| l.to_string()).collect();
            format!(
                "note: {file}: lines {} have syntax errors and were left out",
                lines.join(", ")
            )
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "GET http://a\nHTTP 200\n";

    fn parses(text: &str) -> bool {
        hurl_core::parser::parse_hurl_file(text).is_ok()
    }

    #[test]
    fn leaves_out_broken_requests_and_keeps_every_line_and_number() {
        let content = format!("{GOOD}\n# @name b\nGET http://b\n[Assertz]\nx\n\n# @name c\nPOST http://c\n{{\"a\": 1}}\nHTTP 201\n");
        for (from, to) in [(1, 1), (3, 3)] {
            let p = without_broken(&content, from, to, None).unwrap();
            assert_eq!(p.left_out, [5]);
            assert_eq!(p.text.lines().count(), content.lines().count());
            assert!(parses(&p.text), "{}", p.text);
            for (old, new) in content.lines().zip(p.text.lines()) {
                assert!(old == new || new.is_empty() || new == STAND_IN, "{new}");
            }
            assert!(p
                .text
                .contains("# @name c\nPOST http://c\n{\"a\": 1}\nHTTP 201"));
        }
        // The broken one itself, or a run through it: its own error.
        assert_eq!(without_broken(&content, 2, 2, None), None);
        assert_eq!(without_broken(&content, 1, 3, None), None);
        assert_eq!(without_broken(GOOD, 1, 1, None), None);
    }

    #[test]
    fn a_half_typed_request_does_not_stop_the_one_above_it() {
        for typed in [
            "PO",
            "po",
            "Post http://b",
            "get {{host}}/b\nHTTP 200",
            "GET",
        ] {
            for content in [
                format!("{GOOD}\n{typed}\n"),
                format!("{GOOD}\n# comment\n{typed}\n\n{GOOD}"),
                format!("{typed}\n\n{GOOD}"),
            ] {
                let p = without_broken(&content, 1, 1, None)
                    .unwrap_or_else(|| panic!("left out in:\n{content}"));
                assert!(parses(&p.text), "{}", p.text);
                assert!(p.text.contains(GOOD.trim_end()));
                // On that line itself, the run says what is wrong with it.
                let line = content
                    .lines()
                    .position(|l| l == typed.lines().next().unwrap());
                let at = line.map(|l| l + 1);
                assert_eq!(without_broken(&content, 1, 1, at), None);
                let more = format!("{content}\nGET http://c\n[Nope]\n");
                let p = without_broken(&more, 1, 1, at).unwrap();
                assert!(!parses(&p.text) && !p.text.contains("[Nope]"));
            }
        }
    }

    #[test]
    fn never_drops_part_of_a_request_that_was_asked_for() {
        for rest in [
            "[Assertz]\nstatus == 200",
            "[Asserts]\njsonpath \"$.a\" = 1",
            "HTTP 200\n[Asserts]\n\nstatuss == 200",
            "HTTP 200\n[Captures]\n\nurl {{x}}",
            "HTTP 200\n\nLocation http://b",
            "HTTP 200\n[Captures]\nPO",
            "{\"a\": 1,\n\n}",
        ] {
            let content = format!("GET http://a\n{rest}\n");
            if let Some(p) = without_broken(&content, 1, 1, None) {
                panic!("changed:\n{content}\n->\n{}", p.text);
            }
            // With another broken request below, the message is about the one asked for.
            let content = format!("{content}\nGET http://b\n[Nope]\n");
            if let Some(p) = without_broken(&content, 1, 1, None) {
                assert!(!parses(&p.text), "{}", p.text);
                assert!(p.text.starts_with(&format!("GET http://a\n{rest}\n")));
            }
        }
    }

    #[test]
    fn text_in_a_fenced_body_is_no_request() {
        let content = "POST http://a\n```\n\nget http://x\nGET http://y\n```\nHTTP 200\n\nGET http://b\n[Nope]\n";
        let p = without_broken(content, 1, 1, None).unwrap();
        assert_eq!(p.left_out, [9]);
        assert!(p.text.contains("get http://x\nGET http://y"));
    }
}
