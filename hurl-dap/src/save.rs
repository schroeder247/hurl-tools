//! `save` in the Debug Console: puts what was tried there and worked into the file, as an
//! assert, a capture or a request.

use super::*;
use hurl_embedded::inspect::{self, CheckData};
use hurl_runner::request_edit::{addition, Addition};

/// What worked in the Debug Console last.
#[derive(Clone, Debug)]
pub(crate) enum Tried {
    Assert(String),
    /// A query, and what it gave.
    Query(String, Value),
    Request(String),
}

/// Which request the responses at hand are of.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum About {
    /// One of the file (0-based).
    Entry(usize),
    /// One typed in the console, which the file doesn't have.
    Console,
}

/// Fixes the lines of `checks` for lines added to the file: after which line, how many.
pub(crate) fn move_checks(checks: &mut [CheckData], moved: &[(usize, usize)]) {
    for (after, count) in moved {
        for check in checks.iter_mut() {
            let spans = std::iter::once(&mut check.span)
                .chain(check.predicate.iter_mut())
                .chain(check.steps.iter_mut().map(|s| &mut s.span));
            for span in spans.filter(|s| s.line > *after) {
                span.line += count;
                span.end_line += count;
            }
        }
    }
}

impl HurlDebugSession {
    /// Has the runner go on with the file as it is now.
    pub(crate) fn reload_runner(&mut self) {
        if let (Some(runner), Some(entries)) = (self.runner.as_mut(), &self.entry_hooks) {
            runner.reload(&self.content, entries.clone());
        }
    }

    /// Inserts `lines` after line `after` of the file, which then has `requests` more.
    fn insert(
        &mut self,
        after: usize,
        lines: &[String],
        requests: usize,
    ) -> std::result::Result<(), String> {
        let end = if self.content.contains("\r\n") {
            "\r\n"
        } else {
            "\n"
        };
        let mut content = String::with_capacity(self.content.len() + 256);
        let mut old = self.content.split_inclusive('\n');
        for line in old.by_ref().take(after) {
            content.push_str(line);
        }
        if !content.is_empty() && !content.ends_with('\n') {
            content.push_str(end);
        }
        for line in lines {
            content.push_str(line);
            content.push_str(end);
        }
        content.extend(old);
        let entries = hooks::entry_hooks(&content, &self.scripts)
            .filter(|e| e.len() == self.entries.len() + requests)
            .ok_or("It doesn't fit into the file, so nothing was added.")?;
        let path = self.file_path.clone().ok_or("No file loaded")?;
        fs::write(&path, &content)
            .map_err(|e| format!("Could not write {}: {e}", path.display()))?;

        self.content = content;
        self.entries = entries.iter().map(|e| e.line.saturating_sub(1)).collect();
        self.entry_hooks = Some(entries);
        self.response_lines = hooks::response_lines(&self.content);
        let count = lines.len();
        if let Some(own) = self.breakpoints.get_mut(&source_key(&path)) {
            for b in own.iter_mut().filter(|b| b.line as usize >= after) {
                b.line += count as u32;
            }
        }
        if let Some(l) = self.stop_at_line.as_mut().filter(|l| **l as usize > after) {
            *l += count as u32;
        }
        move_checks(&mut self.followed.checks, &[(after, count)]);
        match self.flight.as_mut() {
            Some(f) => {
                f.moved.push((after, count));
                f.reload = true;
            }
            None => self.reload_runner(),
        }
        Ok(())
    }

    /// Adds a request that ran in the console after the one the session is at. Returns the
    /// lines it is on and its index.
    fn insert_request(
        &mut self,
        text: &str,
        name: &str,
        status: u16,
    ) -> std::result::Result<(usize, usize), String> {
        let count = hooks::entry_hooks(text, &self.scripts).map_or(0, |e| e.len());
        let mut text = text.trim().to_string();
        if hooks::response_lines(&text)
            .last()
            .is_some_and(Option::is_none)
        {
            text.push_str(&format!("\nHTTP {status}"));
        }
        if !name.is_empty() {
            text.insert_str(0, &format!("# @name {name}\n"));
        }
        // It ran before the request the session is about to run, or while inside one.
        let inside = self.flight.is_some() || self.failed;
        let mut index = (self.current_entry + usize::from(inside)).min(self.entries.len());
        // After those that were saved before it.
        while inside && self.skip.contains(&index) {
            index += 1;
        }
        let (after, lines) = addition(&self.content, index, Addition::Request(&text), status)
            .ok_or("The file doesn't parse, so nothing was added.")?;
        self.insert(after, &lines, count)?;
        for i in self.skip.iter_mut().filter(|i| **i >= index) {
            *i += count;
        }
        if inside {
            self.skip.extend(index..index + count);
        } else {
            self.current_entry += count;
        }
        let first = after + 1 + usize::from(lines[0].is_empty());
        Ok((first, index + count - 1))
    }
}

impl HurlDebugAdapter {
    /// Keeps what a console expression gave, for `save`. Only what worked counts.
    pub(crate) fn remember(&mut self, text: &str) {
        let text = match console::as_query(text) {
            Some(query) => query,
            None if text.starts_with('$') => console::jsonpath_query(text),
            None => text.to_string(),
        };
        if !inspect::is_query(&text) {
            return;
        }
        let Ok(check) = self.check(&text) else {
            return;
        };
        self.session.tried = match (&check.predicate, check.error.is_some()) {
            (Some(_), true) => None,
            (Some(_), false) => Some(Tried::Assert(text)),
            (None, _) => check
                .steps
                .last()
                .and_then(|s| s.value.clone())
                .map(|v| Tried::Query(text, v)),
        };
    }

    /// Handles `save` and `save name`.
    pub(crate) fn save(&mut self, name: &str) -> std::result::Result<(String, i64), String> {
        let Some(tried) = self.session.tried.clone() else {
            return Err(
                "Nothing to save: try an assert, a query or a request that works first.".into(),
            );
        };
        let mut chars = name.chars();
        let valid = name.is_empty()
            || chars
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        if !valid {
            return Err(format!(
                "{name} is not a name: use letters, digits, _ and -."
            ));
        }
        if hurl_runner::dotenv::RESERVED.contains(&name) {
            return Err(format!(
                "{name} is a Hurl function: give the capture another name."
            ));
        }
        match &tried {
            Tried::Query(text, _) if name.is_empty() => {
                return Err(format!(
                    "Name the capture, as in: save token\nIt becomes token: {text}"
                ))
            }
            Tried::Assert(_) if !name.is_empty() => {
                return Err("An assert has no name: type save alone.".into())
            }
            _ => {}
        }
        let s = &mut self.session;
        let path = s.file_path.clone().ok_or("No file loaded")?;
        if fs::read_to_string(&path).ok().as_ref() != Some(&s.content) {
            return Err(
                "The file changed since debugging started, so nothing was added to it. Restart debugging to save from here."
                    .into(),
            );
        }
        let status = s.last_response.as_ref().map_or(200, |r| r.status);
        let mut shown = Vec::new();

        // What was tried on a request typed here needs that request in the file.
        let unsaved = match (&tried, s.about) {
            (Tried::Request(text), _) => Some((text.clone(), name)),
            (_, About::Console) => {
                let text = s.console_request.clone();
                Some((text.ok_or("There is no request to add it to.")?, ""))
            }
            _ => None,
        };
        if let Some((text, name)) = unsaved {
            let (line, index) = s.insert_request(&text, name, status)?;
            s.about = About::Entry(index);
            s.console_request = None;
            shown.push((line, text));
        }
        let About::Entry(entry) = s.about else {
            return Err("There is no request to add it to.".into());
        };
        let line = match &tried {
            Tried::Assert(text) => Some((text.clone(), false)),
            Tried::Query(text, _) => Some((format!("{name}: {text}"), true)),
            Tried::Request(_) => None,
        };
        if let Some((text, capture)) = line {
            let what = if capture {
                Addition::Capture(&text)
            } else {
                Addition::Assert(&text)
            };
            let (after, lines) = addition(&s.content, entry + 1, what, status)
                .ok_or("The file doesn't parse, so nothing was added.")?;
            s.insert(after, &lines, 0)?;
            let own = text.lines().count();
            shown.push((after + lines.len() + 1 - own, text));
        }
        s.tried = None;
        if let Tried::Query(_, value) = tried {
            // As if the request had captured it.
            if !plain_text(&value).contains(SECRET_MASK) {
                self.keep_variable(name, value, "saved from the Debug Console")?;
            }
        }
        let file = path.file_name().unwrap_or_default().to_string_lossy();
        let shown: Vec<String> = shown
            .iter()
            .map(|(line, text)| format!("Added to {file}:{line}\n{text}"))
            .collect();
        Ok((shown.join("\n"), 0))
    }
}
