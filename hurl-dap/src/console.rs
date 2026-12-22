//! The Debug Console as a Hurl prompt: requests, queries with filters and predicates,
//! variables and JavaScript, with the state of the paused run.

use super::inside::one_line;
use super::*;
use hurl_embedded::inspect::{self, CheckData, Event as Engine, QUERIES};

const HELP: &str = "\
Type any of these here:
  GET {{host}}/users/1             send a request, with this run's variables, cookies and auth
  jsonpath \"$.items\" count         a query with filters, on the last response
  jsonpath \"$.items\" count == 3    an assert
  $.items[0].name                  JSONPath
  {{host}}/users                   text with variables filled in
  name == value                    compare a variable
  name = value                     set a variable for the requests that follow
  save                             add the assert or request that just worked to the file
  save name                        add the query that just worked as a capture
  js response.json().items.length  JavaScript, with what a hook has in scope
A request can have more lines (Shift+Enter), such as headers, a body and [Captures].
";

type Answer = std::result::Result<(String, i64), String>;

/// Whether console input can take as long as a server or a script does.
pub(crate) fn runs(text: &str) -> bool {
    is_request(text) || text.trim_start().starts_with("js ")
}

/// Whether console input is a request: a method, then a URL.
pub(crate) fn is_request(text: &str) -> bool {
    let mut words = text
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with('#'))
        .unwrap_or("")
        .split_whitespace();
    let method = words.next().unwrap_or("");
    HTTP_METHODS.contains(&method) && words.next().is_some()
}

/// `name = value`, but not a comparison.
fn assignment(text: &str) -> Option<(&str, &str)> {
    let (name, value) = text.split_once('=')?;
    let (name, value) = (name.trim(), value.trim());
    let mut chars = name.chars();
    let named = chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    (named && !value.is_empty() && !value.starts_with(['=', '~'])).then_some((name, value))
}

/// `a == b` or `a != b`, which breakpoint conditions take too. Queries have predicates.
fn compares(text: &str) -> bool {
    let variable = !text.starts_with('$') && !inspect::is_query(text);
    variable && (text.contains("==") || text.contains("!="))
}

/// `$.id == 7` and `$.items count` as the queries they are short for:
/// `jsonpath "$.id" == 7`. `None` for a JSONPath alone.
pub(crate) fn as_query(text: &str) -> Option<String> {
    let text = text.trim();
    if !text.starts_with('$') {
        return None;
    }
    let (mut depth, mut quote) = (0, None);
    let end = text.char_indices().find_map(|(i, c)| {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '[' | '(') => depth += 1,
            (None, ']' | ')') => depth -= 1,
            (None, c) if c.is_whitespace() && depth <= 0 => return Some(i),
            _ => {}
        }
        None
    })?;
    Some(format!(
        "{} {}",
        jsonpath_query(&text[..end]),
        text[end..].trim_start()
    ))
}

/// The Hurl query for a JSONPath.
pub(crate) fn jsonpath_query(path: &str) -> String {
    let path = path.trim().replace('\\', "\\\\").replace('"', "\\\"");
    format!("jsonpath \"{path}\"")
}

/// Whether a value counts as true in a condition.
fn truthy(value: &Value) -> bool {
    match value {
        Value::Null => false,
        Value::Bool(b) => *b,
        Value::Number(n) => n.as_f64() != Some(0.0),
        Value::String(s) => !s.is_empty() && s != "false" && s != "0",
        Value::Array(a) => !a.is_empty(),
        Value::Object(_) => true,
    }
}

impl HurlDebugSession {
    /// Every variable and secret that expressions can use.
    pub(crate) fn known_variables(
        &mut self,
    ) -> (BTreeMap<String, Value>, BTreeMap<String, String>) {
        let mut vars = self.project_variables();
        let mut secrets = self
            .settings()
            .map(|s| s.secrets.clone())
            .unwrap_or_default();
        match &self.scratch {
            Some(s) => {
                vars.extend(s.vars.clone());
                secrets.extend(s.secrets().clone());
            }
            None => vars.extend(
                self.variables
                    .iter()
                    .map(|(k, v)| (k.clone(), Value::String(v.clone()))),
            ),
        }
        // A captured value wins over a secret of the same name, as in the requests; one
        // marked `redact` is both.
        secrets.retain(|k, v| {
            !self.variables.contains_key(k) || vars.get(k).and_then(Value::as_str) == Some(v)
        });
        (vars, secrets)
    }

    /// Where a variable's value comes from.
    pub(crate) fn origin(&mut self, name: &str) -> String {
        if let Some(o) = self.origins.get(name) {
            return o.clone();
        }
        if self.variables.contains_key(name) {
            return "captured".to_string();
        }
        if self.is_secret(name) {
            return "secret".to_string();
        }
        if self.inline_variables.contains_key(name) {
            return "settings, profile or launch configuration".to_string();
        }
        let file = self
            .env_files
            .iter()
            .rev()
            .find(|f| hooks::read_dotenv_files(std::slice::from_ref(f)).contains_key(name));
        match file {
            Some(f) => f
                .strip_prefix(&self.root)
                .unwrap_or(f)
                .display()
                .to_string()
                .replace('\\', "/"),
            None => "environment".to_string(),
        }
    }
}

impl HurlDebugAdapter {
    /// Handles the evaluate request. Watch and hovers get values: JSONPath against the
    /// current response (`$.data.users[0].name`), a Hurl query, a variable (`host` or
    /// `{{host}}`), `status`, or text with templates (`{{host}}/users`), as the next request
    /// would send it. The Debug Console also sends requests and changes variables.
    pub(crate) fn handle_evaluate(
        &mut self,
        request: &Request,
        events: &mut SmallVec<[Event; 4]>,
    ) -> Response {
        let args = request.arguments.as_ref();
        let text = |key: &str| {
            args.and_then(|a| a.get(key))
                .and_then(Value::as_str)
                .unwrap_or("")
                .trim()
                .to_string()
        };
        let expression = text("expression");
        tracing::debug!("Evaluate '{}'", expression);
        let answer = if text("context") == "repl" {
            self.console(&expression, events)
        } else {
            self.value_of(&expression)
        };
        match answer {
            Ok((text, reference)) => Response::success(
                request.seq,
                Some(serde_json::json!({ "result": text, "variablesReference": reference })),
            ),
            Err(message) => Response::error(request.seq, message),
        }
    }

    /// What a Watch expression or a hover gives. Changes and sends nothing.
    fn value_of(&mut self, expression: &str) -> Answer {
        if expression.is_empty() {
            Err(EVALUATE_HELP.to_string())
        } else if let Some(query) = as_query(expression) {
            self.query(&query)
        } else if expression.starts_with('$') {
            self.evaluate_jsonpath(expression)
        } else if inspect::is_query(expression) && expression.contains(char::is_whitespace) {
            self.query(expression)
        } else if expression.contains("{{") {
            self.fill_templates(expression).map(|text| (text, 0))
        } else if let Some(value) = self.session.variable(expression) {
            Ok((value, 0))
        } else if expression == "status" {
            match &self.session.last_response {
                Some(r) => Ok((r.status.to_string(), 0)),
                None => Err(NO_RESPONSE.to_string()),
            }
        } else if inspect::is_query(expression) {
            self.query(expression)
        } else {
            Err(format!("No variable '{expression}' here. {EVALUATE_HELP}"))
        }
    }

    fn console(&mut self, text: &str, events: &mut SmallVec<[Event; 4]>) -> Answer {
        if matches!(text, "help" | "?" | ".help") {
            return Ok((HELP.trim_end().to_string(), 0));
        }
        if is_request(text) {
            return self.send(text, events);
        }
        if text == "save" || text.starts_with("save ") && assignment(text).is_none() {
            return self.save(text[4..].trim());
        }
        if let Some(js) = text.strip_prefix("js ") {
            return self.javascript(js, events);
        }
        if let Some((name, value)) = assignment(text) {
            let value = if value.contains("{{") {
                self.fill_templates(value)?
            } else {
                value.to_string()
            };
            if value.contains(SECRET_MASK) {
                return Err(
                    "A secret can't go into a plain variable: use it in the request itself."
                        .to_string(),
                );
            }
            let shown = self.set_variable(name, &value)?;
            return Ok((format!("{name} = {shown}"), 0));
        }
        if compares(text) {
            return self.truth(text).map(|t| (t.to_string(), 0));
        }
        let answer = self.value_of(text);
        if answer.is_ok() {
            self.remember(text);
        }
        answer.map_err(|e| {
            if e.ends_with(EVALUATE_HELP) {
                e.replace(EVALUATE_HELP, "Type help for what you can do here.")
            } else {
                e
            }
        })
    }

    pub(crate) fn check(&mut self, text: &str) -> std::result::Result<CheckData, String> {
        let (vars, secrets) = self.session.known_variables();
        inspect::evaluate(text, &self.session.responses, &vars, &secrets)
    }

    /// Evaluates a Hurl query or assert. The answer expands into its steps when it has
    /// filters, or into the value itself.
    fn query(&mut self, text: &str) -> Answer {
        let check = self.check(text)?;
        let steps = |a: &mut Self| {
            let children = a.check_variables(&check, None, Some(text));
            let children = children
                .into_iter()
                .filter(|v| v["name"] != "x" || check.predicate.is_some())
                .collect();
            a.session.alloc_var_ref(VarRef::Listed(children))
        };
        if check.predicate.is_some() {
            let verdict = match &check.error {
                None => "passed".to_string(),
                Some(e) => format!("failed: {e}"),
            };
            return Ok((verdict, steps(self)));
        }
        if let Some(e) = check.steps.iter().find_map(|s| s.error.clone()) {
            return Err(e);
        }
        let Some(value) = check.steps.last().and_then(|s| s.value.clone()) else {
            return Ok(("(nothing)".to_string(), 0));
        };
        let reference = if check.steps.len() > 1 {
            steps(self)
        } else {
            self.value_variable("", &value)["variablesReference"]
                .as_i64()
                .unwrap_or(0)
        };
        Ok((format_json_value(&value), reference))
    }

    /// Whether a breakpoint's condition holds: an assert, or a value that isn't empty,
    /// false or zero. `name == value` compares variables.
    pub(crate) fn truth(&mut self, condition: &str) -> std::result::Result<bool, String> {
        let condition = condition.trim();
        if inspect::is_query(condition) {
            let check = self.check(condition)?;
            if check.predicate.is_some() {
                return Ok(check.error.is_none());
            }
            if let Some(e) = check.steps.iter().find_map(|s| s.error.clone()) {
                return Err(e);
            }
            let value = check.steps.last().and_then(|s| s.value.clone());
            return Ok(value.is_some_and(|v| truthy(&v)));
        }
        if condition.starts_with('$') {
            if let Some(query) = as_query(condition) {
                return self.truth(&query);
            }
            return self.truth(&jsonpath_query(condition));
        }
        let (vars, secrets) = self.session.known_variables();
        let side = |text: &str| -> std::result::Result<String, String> {
            let text = text.trim();
            let quoted = text.len() > 1
                && (text.starts_with('"') && text.ends_with('"')
                    || text.starts_with('\'') && text.ends_with('\''));
            if quoted {
                return Ok(text[1..text.len() - 1].to_string());
            }
            if text.contains("{{") {
                return inspect::render(text, &vars, &secrets, true);
            }
            if let Some(v) = vars.get(text) {
                return Ok(plain_text(v));
            }
            if let Some(v) = secrets.get(text) {
                return Ok(v.clone());
            }
            if text.parse::<f64>().is_ok() || matches!(text, "true" | "false" | "null") {
                return Ok(text.to_string());
            }
            Err(format!("no variable '{text}' here"))
        };
        for (op, equal) in [("==", true), ("!=", false)] {
            if let Some((a, b)) = condition.split_once(op) {
                return Ok((side(a)? == side(b)?) == equal);
            }
        }
        Ok(truthy(&Value::String(side(condition)?)))
    }

    /// The state requests typed here run with.
    fn scratch(&mut self) -> std::result::Result<hooks::Scratch, String> {
        if self.session.scratch.is_none() {
            let runner = self.session.runner().map_err(|e| format!("{e:#}"))?;
            let scratch = runner.scratch();
            self.session.scratch = Some(scratch);
        }
        let mut scratch = self
            .session
            .scratch
            .clone()
            .ok_or("Nothing is being debugged")?;
        // Hooks that run for the console aren't stepped through.
        scratch.without_debugging();
        Ok(scratch)
    }

    /// Sends a request typed in the console.
    fn send(&mut self, text: &str, events: &mut SmallVec<[Event; 4]>) -> Answer {
        let scratch = self.scratch()?;
        hurl_script::start_engine();
        let done = scratch.run(text).map_err(|e| format!("{e:#}"))?;
        self.keep_secrets(&done.secrets)?;
        for (name, value) in done
            .set
            .iter()
            .filter(|(k, _)| !done.secrets.contains_key(*k))
        {
            // Captures and hooks: they are there for the requests that follow.
            self.keep_variable(name, value.clone(), "set in the Debug Console")?;
        }
        if let Some(f) = self.session.flight.as_mut() {
            let (before, after) = done.cookies;
            f.reply.cookies = Some(match f.reply.cookies.take() {
                Some((first, _)) => (first, after),
                None => (before, after),
            });
        }
        let mut error = None;
        for o in &done.outcomes {
            for (script, level, message) in &o.logs {
                let category = match level.as_str() {
                    "error" | "warn" => "stderr",
                    _ => "console",
                };
                events.push(Event::output(category, format!("[{script}] {message}\n")));
            }
            for (_, message) in &o.failures {
                events.push(Event::output("stderr", format!("{message}\n")));
            }
            if o.exit_code != 0 && o.skipped.is_none() {
                error = first_error_line(&o.stderr).or(Some("The request failed".to_string()));
            }
        }
        for (name, value) in &done.set {
            let value = one_line(&format_json_value(&self.session.shown(value)), 120);
            events.push(Event::output("console", format!("{name} = {value}\n")));
        }
        let responses = done.events.iter().rev().find_map(|e| match e {
            Engine::Response { responses, .. } => Some(responses.clone()),
            _ => None,
        });
        let Some(responses) = responses else {
            return match done.outcomes.last().and_then(|o| o.skipped.clone()) {
                Some(reason) => Ok((format!("Not sent: {reason}"), 0)),
                None => Err(error.unwrap_or_else(|| "The request failed".to_string())),
            };
        };
        let duration = responses.last().map(|r| r.duration()).unwrap_or_default();
        self.session.show_responses(responses);
        if self.session.client_invalidates {
            events.push(Event::invalidated());
        }
        if let Some(e) = error {
            events.push(Event::output("stderr", format!("{e}\n")));
        }
        let Some(r) = &self.session.last_response else {
            return Err(NO_RESPONSE.to_string());
        };
        self.session.tried = Some(save::Tried::Request(text.to_string()));
        self.session.about = save::About::Console;
        self.session.console_request = Some(text.to_string());
        let head = format!("{} in {} ms", r.status, duration.as_millis());
        let json = r.body_json.clone();
        let body = match &json {
            Some(j) => serde_json::to_string_pretty(j).unwrap_or_default(),
            None => r.body.clone(),
        };
        let cut = if body.len() > 4000 {
            format!(
                "{}…\n({} characters: use $ or body for the rest)",
                prefix(&body, 4000),
                body.chars().count()
            )
        } else {
            body
        };
        let reference = match json {
            Some(v @ (Value::Object(_) | Value::Array(_))) => {
                self.session.alloc_var_ref(VarRef::Value(v))
            }
            _ => 0,
        };
        Ok((format!("{head}\n{cut}").trim_end().to_string(), reference))
    }

    fn javascript(&mut self, js: &str, events: &mut SmallVec<[Event; 4]>) -> Answer {
        let scratch = self.scratch()?;
        hurl_script::start_engine();
        let response = self.session.responses.last().map(|r| {
            let headers = r.headers.iter().map(|(name, value)| hurl_script::Header {
                name: name.clone(),
                value: value.clone(),
            });
            hurl_script::ResponseInfo {
                status: r.status as u16,
                headers: headers.collect(),
                body: r.text(),
                ..Default::default()
            }
        });
        let out = scratch.eval_js(js, response).map_err(|e| {
            let text = format!("{e:#}").replace("console.js:1: ", "");
            text.lines().next().unwrap_or_default().to_string()
        })?;
        for line in &out.logs {
            events.push(Event::output("console", format!("{line}\n")));
        }
        for (name, value) in out.set {
            self.keep_variable(&name, value, "set in the Debug Console")?;
        }
        match out.value.map(|v| self.session.shown(&v)) {
            Some(v) => {
                let reference = self.value_variable("", &v)["variablesReference"]
                    .as_i64()
                    .unwrap_or(0);
                Ok((format_json_value(&v), reference))
            }
            None => Ok(("undefined".to_string(), 0)),
        }
    }

    /// Handles the completions request of the Debug Console.
    pub(crate) fn handle_completions(&mut self, request: &Request) -> Response {
        let args = request.arguments.as_ref();
        let text = args
            .and_then(|a| a.get("text"))
            .and_then(Value::as_str)
            .unwrap_or("");
        let column = args
            .and_then(|a| a.get("column"))
            .and_then(Value::as_u64)
            .unwrap_or(1) as usize;
        // Columns count UTF-16 units from 1.
        let units: Vec<u16> = text.encode_utf16().take(column.saturating_sub(1)).collect();
        let before = String::from_utf16_lossy(&units);
        let word_at = before
            .rfind(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '-'))
            .map_or(0, |i| {
                i + before[i..].chars().next().map_or(1, char::len_utf8)
            });
        let word = &before[word_at..];
        let lead = &before[..word_at];
        let mut items: Vec<(String, String, &str)> = Vec::new();
        let (vars, secrets) = self.session.known_variables();
        let names = vars.keys().chain(secrets.keys()).cloned();
        let names = names.filter(|n| !n.starts_with(hurl_script::FORMER_SECRET));
        if lead.trim_end().ends_with("{{") {
            items.extend(names.map(|n| (n.clone(), format!("{n}}}}}"), "variable")));
        } else if lead.trim().is_empty() {
            items.extend(names.map(|n| (n.clone(), n, "variable")));
            for (query, argument) in QUERIES {
                let text = match (*argument, *query) {
                    (true, "jsonpath") => "jsonpath \"$.".to_string(),
                    (true, q) => format!("{q} \""),
                    (false, q) => q.to_string(),
                };
                items.push((query.to_string(), text, "function"));
            }
            for method in HTTP_METHODS {
                items.push((method.to_string(), format!("{method} "), "keyword"));
            }
            for (word, text) in [("js", "js "), ("help", "help"), ("save", "save")] {
                items.push((word.to_string(), text.to_string(), "keyword"));
            }
        } else if (inspect::is_query(before.trim_start()) || before.trim_start().starts_with('$'))
            && before.matches('"').count().is_multiple_of(2)
        {
            for filter in inspect::FILTERS {
                items.push((filter.to_string(), filter.to_string(), "function"));
            }
        }
        items.sort();
        items.dedup();
        let length = word.encode_utf16().count();
        let start = column.saturating_sub(length);
        let targets: Vec<Value> = items
            .into_iter()
            .filter(|(label, _, _)| label.to_lowercase().starts_with(&word.to_lowercase()))
            .map(|(label, text, kind)| {
                serde_json::json!({
                    "label": label, "text": text, "type": kind, "start": start, "length": length
                })
            })
            .collect();
        Response::success(request.seq, Some(serde_json::json!({ "targets": targets })))
    }
}
