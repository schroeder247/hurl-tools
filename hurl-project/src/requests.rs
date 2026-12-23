//! Which lines of a `.hurl` file start a request.
//!
//! Works on text that doesn't parse, as a file does while someone types in it. Hurl takes
//! any word in capitals as a method, so `LOCK {{host}}/x` and `GTE http://x` are requests
//! too. Lines of a ``` body never are, whatever they look like. The VS Code extension
//! (`model.ts`) and the Neovim plugin (`project.lua`) have the same rules, checked against
//! the same file.

/// The methods Hurl files use, the common ones first.
pub const METHODS: &[&str] = &[
    "GET", "POST", "PUT", "DELETE", "PATCH", "HEAD", "OPTIONS", "CONNECT", "TRACE", "QUERY",
    "LINK", "UNLINK", "PURGE", "LOCK", "UNLOCK", "PROPFIND", "VIEW",
];

/// Whether `text` begins like a request's URL.
pub fn is_url_start(text: &str) -> bool {
    ["http://", "https://", "{{", "/"]
        .iter()
        .any(|p| text.starts_with(p))
}

/// Whether `line` starts a request, going by the line alone: see [`request_lines`] for the
/// lines of a file.
pub fn is_request_line(line: &str) -> bool {
    let Some((word, rest)) = line.trim().split_once([' ', '\t']) else {
        return false;
    };
    if !word.bytes().all(|b| b.is_ascii_uppercase()) || word == "HTTP" {
        return false;
    }
    METHODS.contains(&word) || is_url_start(rest.trim_start())
}

/// Like [`is_request_line`], and also a method whose URL isn't typed yet (`GET `).
pub fn begins_request(line: &str) -> bool {
    let line = line.trim_start();
    let word = line.split([' ', '\t']).next().unwrap_or("");
    is_request_line(line) || (word.len() < line.len() && METHODS.contains(&word))
}

/// For each of `lines`, whether it can be a request, header, section or comment: false for
/// the lines of a ``` block, from the one that starts with ``` to the one that closes it.
/// The line of an assert that opens one (`body == ```) is still an assert.
pub fn outside_bodies<S: AsRef<str>>(lines: &[S]) -> Vec<bool> {
    let mut inside = false;
    lines
        .iter()
        .map(|line| {
            let line = line.as_ref();
            let trimmed = line.trim_start();
            if !inside && trimmed.starts_with('#') {
                return true;
            }
            let was_inside = inside;
            inside ^= line.matches("```").count() % 2 == 1;
            !was_inside && !trimmed.starts_with("```")
        })
        .collect()
}

/// The lines (0-based) of `lines` that start a request, in order. The position of a line
/// in the result is the request's number, from 0.
pub fn request_lines<S: AsRef<str>>(lines: &[S]) -> Vec<usize> {
    lines_that(lines, is_request_line)
}

/// Like [`request_lines`], with the ones whose URL isn't typed yet ([`begins_request`]).
pub fn begun_request_lines<S: AsRef<str>>(lines: &[S]) -> Vec<usize> {
    lines_that(lines, begins_request)
}

fn lines_that<S: AsRef<str>>(lines: &[S], is: fn(&str) -> bool) -> Vec<usize> {
    let outside = outside_bodies(lines);
    let found = lines.iter().zip(outside).enumerate();
    found
        .filter(|(_, (line, outside))| *outside && is(line.as_ref()))
        .map(|(i, _)| i)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_starts_with_a_method_and_a_url() {
        for line in [
            "GET http://x",
            "  POST {{host}}/a",
            "LOCK {{host}}/file",
            "PURGE\thttps://x",
            "QUERY /search",
            "GTE http://x",
            "GET host.example/x",
        ] {
            assert!(is_request_line(line), "{line}");
        }
        for line in [
            "GET",
            "GET ",
            "GETTING x",
            "get http://x",
            "HTTP 200",
            "HTTP {{status}}",
            "Accept: x",
            "[Asserts]",
            "",
            "OK then",
        ] {
            assert!(!is_request_line(line), "{line}");
        }
        assert!(begins_request("GET ") && !begins_request("GET") && !begins_request("GETTING x"));
        assert!(!begins_request("HTTP 200") && !begins_request(""));
    }

    /// The same file is read by the tests of the VS Code extension and the Neovim plugin.
    #[test]
    fn finds_the_requests_every_editor_finds() {
        let dir = concat!(
            env!("CARGO_MANIFEST_DIR"),
            "/../editors/vscode/src/test/fixtures/requests/"
        );
        let read = |name: &str| std::fs::read_to_string(format!("{dir}{name}")).unwrap();
        let text = read("requests.hurl");
        let lines: Vec<&str> = text.lines().collect();
        let found: Vec<(usize, &str)> = request_lines(&lines)
            .into_iter()
            .map(|i| (i + 1, lines[i].split_whitespace().next().unwrap()))
            .collect();
        let expected = read("requests.json");
        let expected: Vec<(usize, &str)> = serde_json::from_str(&expected).unwrap();
        assert_eq!(found, expected);
    }

    #[test]
    fn body_lines_are_not_requests() {
        let text = "POST http://x\n```\nGET http://in-body\n```\nHTTP 200\n[Asserts]\nbody == ```GET /a\nPUT http://in-assert\n```\n# ``` in a comment\nLOCK http://y\n";
        let lines: Vec<&str> = text.lines().collect();
        assert_eq!(request_lines(&lines), [0, 10]);
        let outside = outside_bodies(&lines);
        assert!(!outside[1] && !outside[2] && !outside[3] && outside[4] && outside[6]);
        assert!(!outside[7] && !outside[8] && outside[9]);
        assert_eq!(request_lines(&["```x```", "GET http://y"]), [1]);
    }
}
