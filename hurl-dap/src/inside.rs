//! Stepping inside a request: its hooks, the final request before it is sent, the
//! response, and each capture and assert with the value after every filter.
//!
//! The request runs on its own thread, which waits at each [`Stage`] until the session
//! goes on.

use super::*;
use hurl_embedded::inspect::{CallData, CheckData, Edit, Event as Engine, RequestData, Span};
use hurl_runner::hooks::{EntryOutcome, Stage, StageReply};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender};
use std::time::Duration;

/// How far to run.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Go {
    /// To the next breakpoint, or the end of the request.
    Through,
    /// To the next step inside the request.
    Next,
}

/// How a request came to a stop.
pub(crate) enum Ran {
    /// Paused inside it.
    Paused,
    /// It is over; whether the file stops there.
    Done(bool),
}

/// Which of the debugger's step buttons was pressed.
#[derive(Clone, Copy, PartialEq)]
pub(crate) enum Step {
    Over,
    In,
    Out,
}

/// Where inside a request the session is paused.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum At {
    /// Before a hook runs.
    Hook { title: String, line: u32 },
    /// Before the request is sent.
    Ready,
    /// The response is in, and the file checks nothing in it.
    Answered,
    /// On a capture or assert; with the step of it that was reached, when stepped into.
    Check(usize, Option<usize>),
}

enum FromRequest {
    Stage(Box<Stage>),
    Done(Box<EntryRunner>, Box<Result<EntryOutcome>>),
}

/// A request that is running, or paused inside.
pub(crate) struct Flight {
    entry: usize,
    to: Sender<StageReply>,
    from: Receiver<FromRequest>,
    thread: std::thread::JoinHandle<()>,
    pub(crate) at: At,
    /// Changes made while paused, handed over when the request goes on.
    pub(crate) reply: StageReply,
    /// The request's own responses, which the console's own requests don't replace.
    responses: Vec<ResponseData>,
    /// Lines that were added to the file since Hurl read it: where, and how many.
    pub(crate) moved: Vec<(usize, usize)>,
    /// The file changed: the runner reads it again when it is back.
    pub(crate) reload: bool,
}

/// What the session knows about the request it last ran, or is in.
#[derive(Default)]
pub(crate) struct Followed {
    pub(crate) request: Option<RequestData>,
    pub(crate) calls: Vec<CallData>,
    pub(crate) checks: Vec<CheckData>,
}

/// A breakpoint, on a 0-based line.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct Breakpoint {
    pub(crate) line: u32,
    pub(crate) condition: Option<String>,
}

/// Text on one line, cut to about `max` bytes.
pub(crate) fn one_line(text: &str, max: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.len() > max {
        format!("{}…", prefix(&text, max))
    } else {
        text
    }
}

/// Names of a list as the panes show them: `a`, and `a (2)` for the second `a`.
fn numbered(list: &[(String, String)]) -> Vec<String> {
    let mut names: Vec<String> = Vec::with_capacity(list.len());
    for (i, (name, _)) in list.iter().enumerate() {
        let before = list[..i].iter().filter(|(n, _)| n == name).count();
        names.push(match before {
            0 => name.clone(),
            n => format!("{name} ({})", n + 1),
        });
    }
    names
}

fn ms(us: u64) -> String {
    let ms = us as f64 / 1000.0;
    if ms < 10.0 {
        format!("{ms:.1} ms")
    } else {
        format!("{ms:.0} ms")
    }
}

fn size(bytes: usize) -> String {
    match bytes {
        0..=1023 => format!("{bytes} B"),
        1024..=1048575 => format!("{:.1} KB", bytes as f64 / 1024.0),
        _ => format!("{:.1} MB", bytes as f64 / 1048576.0),
    }
}

/// The phases of a call and how long each took. A phase that didn't happen (the connection
/// was reused, there is no TLS) is left out.
fn phases(call: &CallData) -> Vec<(&'static str, u64)> {
    let t = &call.timings;
    let mut out = Vec::new();
    let mut last = 0;
    let mut phase = |name, end: u64| {
        if end > last {
            out.push((name, end - last));
            last = end;
        }
    };
    if t.connect > 0 {
        phase("DNS lookup", t.name_lookup);
        phase("TCP connect", t.connect);
        phase("TLS handshake", t.app_connect);
    }
    phase("Request sent", t.pre_transfer);
    phase("Waiting for the server", t.start_transfer);
    phase("Download", t.total);
    out
}

/// The path of a URL, for short titles.
fn path_of(url: &str) -> &str {
    let rest = url.split_once("://").map_or(url, |(_, r)| r);
    rest.find('/').map_or("/", |i| &rest[i..])
}

/// One call as a line of the Debug Console.
fn call_line(call: &CallData) -> String {
    let phases: Vec<String> = phases(call)
        .iter()
        .filter(|(_, us)| *us >= 50)
        .map(|(name, us)| format!("{} {}", name.to_lowercase(), ms(*us)))
        .collect();
    let location = call
        .location
        .as_ref()
        .filter(|_| (300..400).contains(&call.status))
        .map(|l| format!(" to {l}"))
        .unwrap_or_default();
    let reused = if call.timings.connect == 0 {
        "connection reused, "
    } else {
        ""
    };
    format!(
        "{} {} → {}{location} ({}, {}, {}: {reused}{})\n",
        call.method,
        call.url,
        call.status,
        call.version,
        size(call.response_size),
        ms(call.timings.total),
        phases.join(", ")
    )
}

/// A call's details, for the Wire scope.
fn call_fields(call: &CallData) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    let mut add = |name: &str, value: String| out.push((name.to_string(), value));
    if call.timings.connect == 0 {
        add("Connection", "reused".into());
    }
    for (name, us) in phases(call) {
        add(name, ms(us));
    }
    add("Total", ms(call.timings.total));
    add("Server", call.ip.clone());
    add("Protocol", call.version.clone());
    if let Some(l) = &call.location {
        add("Location", l.clone());
    }
    add("Sent", size(call.request_size));
    add("Received", size(call.response_size));
    if let Some([subject, issuer, expires]) = &call.certificate {
        for (name, value) in [
            ("Certificate", subject),
            ("Issued by", issuer),
            ("Expires", expires),
        ] {
            if let Some(v) = value {
                add(name, v.clone());
            }
        }
    }
    out
}

/// libcurl's log lines that say what a connection is waiting for.
fn telling(text: &str) -> bool {
    [
        "Trying ",
        "Connected to ",
        "Established connection",
        "SSL connection using",
        "Could not resolve",
        "connect to ",
        "Resolving ",
    ]
    .iter()
    .any(|p| text.trim_start_matches("* ").starts_with(p))
}

/// The last line of a check.
fn check_end(check: &CheckData) -> usize {
    let steps = check.steps.iter().map(|s| s.span.end_line);
    let predicate = check.predicate.map(|p| p.end_line);
    steps
        .chain(predicate)
        .max()
        .unwrap_or(check.span.line)
        .max(check.span.line)
}

impl HurlDebugSession {
    /// Starts the request at `entry` (0-based) on its own thread.
    fn start_flight(&mut self, entry: usize) -> Result<()> {
        self.reset_var_refs();
        self.followed = Followed::default();
        self.logged.clear();
        self.runner()?;
        // Hooks run on the request's thread; the engine they share starts on this one.
        if self.entry_hooks.as_deref().is_some_and(hooks::has_hooks) {
            hurl_script::start_engine();
        }
        let mut runner = self.runner.take().context("no request runner")?;
        self.scratch = Some(runner.scratch());
        let (to, replies) = mpsc::channel::<StageReply>();
        let (tell, from) = mpsc::channel();
        let stages = tell.clone();
        runner.follow(Some(Box::new(move |stage| {
            let waits = !matches!(
                stage,
                Stage::Engine(Engine::Wire { .. } | Engine::Call { .. })
            );
            let gone = || anyhow::anyhow!("the debugger ended");
            stages
                .send(FromRequest::Stage(Box::new(stage)))
                .map_err(|_| gone())?;
            if waits {
                replies.recv().map_err(|_| gone())
            } else {
                Ok(StageReply::default())
            }
        })));
        let thread = std::thread::Builder::new()
            .name("request".into())
            .stack_size(8 * 1024 * 1024)
            .spawn(move || {
                let outcome = runner.run_entry(entry as u32 + 1, false);
                runner.follow(None);
                let _ = tell.send(FromRequest::Done(Box::new(runner), Box::new(outcome)));
            })
            .context("starting the request")?;
        self.flight = Some(Flight {
            entry,
            to,
            from,
            thread,
            at: At::Ready,
            reply: StageReply::default(),
            responses: Vec::new(),
            moved: Vec::new(),
            reload: false,
        });
        Ok(())
    }

    /// Gives up the request that is paused, if any. Nothing more of it is sent.
    pub(crate) fn drop_flight(&mut self) {
        if let Some(flight) = self.flight.take() {
            drop(flight.to);
            drop(flight.from);
            let _ = flight.thread.join();
        }
    }

    /// Sets a variable the session shows and evaluates with, and says where it came from.
    pub(crate) fn learn(&mut self, name: &str, value: Value, origin: String) {
        let shown = plain_text(&self.shown(&value));
        self.variables.insert(name.to_string(), shown);
        self.origins.insert(name.to_string(), origin);
        if let Some(s) = self.scratch.as_mut() {
            s.vars.insert(name.to_string(), value.clone());
            s.dynamic.insert(name.to_string(), value);
        }
    }

    /// Makes `responses` the ones the panes and expressions look at.
    pub(crate) fn show_responses(&mut self, responses: Vec<ResponseData>) {
        self.last_response = responses.last().map(|r| {
            let body = r.text();
            let binary = body.is_none();
            let body = body.unwrap_or_default();
            ResponseInfo {
                status: r.status as u16,
                headers: r.headers.clone(),
                body_json: serde_json::from_str::<Value>(&body).ok(),
                body: if binary {
                    "(binary body)".to_string()
                } else {
                    body
                },
            }
        });
        self.responses = responses;
        self.about = save::About::Entry(self.current_entry);
    }

    /// Shows what hooks logged. `logs` are all of the request's so far, or of its end:
    /// those that were shown before are left out.
    pub(crate) fn show_logs(
        &mut self,
        logs: &[(String, String, String)],
        end: bool,
        events: &mut SmallVec<[Event; 4]>,
    ) {
        let mut before = self.logged.clone();
        for log in logs {
            if let Some(i) = before.iter().position(|b| b == log) {
                before.remove(i);
                continue;
            }
            let (script, level, message) = log;
            let category = match level.as_str() {
                "error" | "warn" => "stderr",
                _ => "console",
            };
            events.push(Event::output(category, format!("[{script}] {message}\n")));
            self.logged.push(log.clone());
        }
        if end {
            self.logged.clear();
        }
    }

    /// The text of the file at `span`, on one line.
    pub(crate) fn source(&self, span: &Span) -> String {
        let lines: Vec<&str> = self.content.lines().collect();
        let mut out = String::new();
        for n in span.line..=span.end_line {
            let Some(line) = n.checked_sub(1).and_then(|i| lines.get(i)) else {
                break;
            };
            let from = if n == span.line {
                span.column.max(1) - 1
            } else {
                0
            };
            let to = if n == span.end_line {
                span.end_column.max(1) - 1
            } else {
                usize::MAX
            };
            out.extend(line.chars().skip(from).take(to.saturating_sub(from)));
            out.push(' ');
        }
        one_line(&out, 200)
    }

    /// What a check is, for titles: `capture token`, or the assert itself.
    pub(crate) fn check_title(&self, check: &CheckData) -> String {
        match check.kind.as_str() {
            "status" => match self.followed.calls.last() {
                Some(c) => format!("Response {}", c.status),
                None => "Response".to_string(),
            },
            "capture" => format!("Capture {}", check.name.as_deref().unwrap_or("?")),
            "header" => "Response header".to_string(),
            "body" => "Response body".to_string(),
            _ => {
                let first = check.steps.first().map(|s| s.span);
                let last = check.predicate.or(first);
                match (first, last) {
                    (Some(a), Some(b)) => format!(
                        "Assert {}",
                        self.source(&Span {
                            line: a.line,
                            column: a.column,
                            end_line: b.end_line,
                            end_column: b.end_column,
                        })
                    ),
                    _ => "Assert".to_string(),
                }
            }
        }
    }

    /// Takes in what the check at `index` captured.
    fn pass_check(&mut self, index: usize) {
        let Some(check) = self.followed.checks.get(index) else {
            return;
        };
        if check.kind != "capture" || check.error.is_some() {
            return;
        }
        let (Some(name), Some(value)) = (
            check.name.clone(),
            check.steps.last().and_then(|s| s.value.clone()),
        ) else {
            return;
        };
        let origin = format!(
            "captured by request {}, line {}",
            self.current_entry + 1,
            check.span.line
        );
        if plain_text(&value).contains(SECRET_MASK) {
            // Shown as dots; the real value is there once the request is done.
            self.variables.insert(name.clone(), plain_text(&value));
            self.origins.insert(name, origin);
        } else {
            self.learn(&name, value, origin);
        }
    }

    /// The breakpoints of the program's own file.
    fn own_breakpoints(&self) -> Vec<Breakpoint> {
        self.file_path
            .as_deref()
            .and_then(|p| self.breakpoints.get(&source_key(p)))
            .cloned()
            .unwrap_or_default()
    }

    /// The 0-based lines of what the request at `entry` checks in its response.
    fn response_span(&self, entry: usize) -> std::ops::Range<u32> {
        match self.response_lines.get(entry) {
            Some(Some((first, last))) => first - 1..*last,
            _ => 0..0,
        }
    }

    /// Conditions of the breakpoints before the request at `entry`: on it, its hook
    /// comments and its body. Those in its response part stop there instead.
    pub(crate) fn entry_breakpoints(&self, entry: usize) -> Vec<Breakpoint> {
        let span = self.entry_span(entry);
        let response = self.response_span(entry);
        let mut own = self.own_breakpoints();
        own.retain(|b| span.contains(&b.line) && !response.contains(&b.line));
        own
    }
}

impl HurlDebugAdapter {
    /// Runs the current request, from its start or from where it is paused inside.
    pub(crate) fn run_request(&mut self, go: Go, events: &mut SmallVec<[Event; 4]>) -> Ran {
        if self.session.flight.is_none() {
            let entry = self.session.current_entry;
            tracing::debug!(
                "Executing entry {} of {}",
                entry + 1,
                self.session.entries.len()
            );
            if let Err(e) = self.session.start_flight(entry) {
                return Ran::Done(self.session.take_outcome(entry, Err(e), events));
            }
        } else if self.within_checks(go, events) {
            return Ran::Paused;
        } else if !self.release() {
            return self.lost(events);
        }
        self.follow(go, events)
    }

    /// Moves on among the captures and asserts of the response, which are all evaluated
    /// already. False when the request itself has to go on.
    fn within_checks(&mut self, go: Go, events: &mut SmallVec<[Event; 4]>) -> bool {
        let s = &mut self.session;
        let Some(At::Check(at, _)) = s.flight.as_ref().map(|f| f.at.clone()) else {
            return false;
        };
        // The panes go back to this request, in case the console ran others.
        let own = s.flight.as_ref().map(|f| f.responses.clone());
        if let Some(own) = own.filter(|own| *own != s.responses) {
            s.show_responses(own);
        }
        s.reset_var_refs();
        self.stop_at_check(at + 1, go, events)
    }

    /// Pauses at the first check from `from` on that `go` stops at.
    fn stop_at_check(&mut self, from: usize, go: Go, events: &mut SmallVec<[Event; 4]>) -> bool {
        for index in from..self.session.followed.checks.len() {
            self.session.pass_check(index);
            let hit = go == Go::Through && self.breakpoint_at_check(index, events);
            if go == Go::Next || hit {
                if let Some(f) = self.session.flight.as_mut() {
                    f.at = At::Check(index, None);
                }
                self.stopped(if hit { "breakpoint" } else { "step" }, events);
                return true;
            }
        }
        false
    }

    fn breakpoint_at_check(&mut self, index: usize, events: &mut SmallVec<[Event; 4]>) -> bool {
        let entry = self.session.current_entry;
        let checks = &self.session.followed.checks;
        let after = match index {
            0 => 0,
            i => check_end(&checks[i - 1]),
        };
        let end = check_end(&checks[index]);
        let response = self.session.response_span(entry);
        let mut hits = self.session.own_breakpoints();
        hits.retain(|b| {
            let line = b.line as usize + 1;
            response.contains(&b.line) && line > after && line <= end
        });
        hits.iter().any(|b| self.condition_holds(b, events))
    }

    /// Whether a breakpoint stops: it has no condition, or one that holds. One that can't
    /// be evaluated stops, and says why.
    pub(crate) fn condition_holds(
        &mut self,
        breakpoint: &Breakpoint,
        events: &mut SmallVec<[Event; 4]>,
    ) -> bool {
        let Some(condition) = &breakpoint.condition else {
            return true;
        };
        match self.truth(condition) {
            Ok(holds) => holds,
            Err(e) => {
                events.push(Event::output(
                    "stderr",
                    format!(
                        "The condition of the breakpoint on line {} can't be evaluated, so it stops: {condition}: {e}\n",
                        breakpoint.line + 1
                    ),
                ));
                true
            }
        }
    }

    /// Lets the paused request go on, with the changes made meanwhile.
    fn release(&mut self) -> bool {
        self.session.flight.as_mut().is_some_and(|f| {
            let reply = std::mem::take(&mut f.reply);
            f.to.send(reply).is_ok()
        })
    }

    /// The request's thread is gone without a result: it panicked.
    fn lost(&mut self, events: &mut SmallVec<[Event; 4]>) -> Ran {
        let entry = self.session.current_entry;
        self.session.drop_flight();
        let error = anyhow::anyhow!("the request ended unexpectedly");
        Ran::Done(self.session.take_outcome(entry, Err(error), events))
    }

    /// Follows the request until `go` stops it or it is over.
    fn follow(&mut self, go: Go, events: &mut SmallVec<[Event; 4]>) -> Ran {
        // libcurl's log, shown only while a connection keeps the person waiting.
        let mut wire: Vec<String> = Vec::new();
        loop {
            let Some(flight) = self.session.flight.as_ref() else {
                return self.lost(events);
            };
            let message = match flight.from.recv_timeout(Duration::from_millis(1500)) {
                Ok(m) => m,
                Err(RecvTimeoutError::Timeout) => {
                    for text in wire.drain(..) {
                        send_now(&Event::output("console", format!("{text}\n")));
                    }
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return self.lost(events),
            };
            let stage = match message {
                FromRequest::Done(runner, outcome) => {
                    let Some(flight) = self.session.flight.take() else {
                        return self.lost(events);
                    };
                    let _ = flight.thread.join();
                    self.session.scratch = Some(runner.scratch());
                    self.session.runner = Some(*runner);
                    if flight.reload {
                        self.session.reload_runner();
                    }
                    // The panes show this request, whatever the console ran meanwhile.
                    if flight.responses != self.session.responses {
                        self.session.show_responses(flight.responses);
                    }
                    let stop = self.session.take_outcome(flight.entry, *outcome, events);
                    return Ran::Done(stop);
                }
                FromRequest::Stage(stage) => *stage,
            };
            let at = match stage {
                Stage::Engine(Engine::Wire { text }) => {
                    if telling(&text) {
                        wire.push(text);
                    }
                    continue;
                }
                Stage::Engine(Engine::Call { call }) => {
                    wire.clear();
                    events.push(Event::output("console", call_line(&call)));
                    self.session.followed.calls.push(*call);
                    continue;
                }
                Stage::Hook {
                    phase,
                    script,
                    line,
                } => Some(At::Hook {
                    title: format!("{} hook {script}", phase.as_str()),
                    line,
                }),
                Stage::HookDone {
                    script,
                    set,
                    shown,
                    logs,
                } => {
                    self.session.show_logs(&logs, false, events);
                    for ((name, value), (_, shown)) in set.into_iter().zip(shown) {
                        let text = one_line(&format_json_value(&shown), 120);
                        events.push(Event::output(
                            "console",
                            format!("{script} set {name} = {text}\n"),
                        ));
                        self.session.learn(&name, value, format!("set by {script}"));
                    }
                    None
                }
                Stage::Retry { script, attempt } => {
                    events.push(Event::output(
                        "console",
                        format!("{script} has the request run again (retry {attempt})\n"),
                    ));
                    None
                }
                Stage::Engine(Engine::Request { attempt, request }) => {
                    if attempt > 1 {
                        events.push(Event::output(
                            "console",
                            format!("Attempt {attempt} (the request's retry option)\n"),
                        ));
                    }
                    self.session.followed = Followed {
                        request: Some(request),
                        ..Default::default()
                    };
                    if let Some(f) = self.session.flight.as_mut() {
                        // Hurl has read the file by now.
                        f.moved.clear();
                    }
                    Some(At::Ready)
                }
                Stage::Engine(Engine::Response {
                    responses,
                    mut checks,
                }) => {
                    let moved = self.session.flight.as_ref().map(|f| f.moved.clone());
                    save::move_checks(&mut checks, &moved.unwrap_or_default());
                    let none = checks.is_empty();
                    self.session.show_responses(responses.clone());
                    self.session.followed.checks = checks;
                    if let Some(f) = self.session.flight.as_mut() {
                        f.responses = responses;
                    }
                    if self.stop_at_check(0, go, events) {
                        return Ran::Paused;
                    }
                    none.then_some(At::Answered)
                }
            };
            if let (Go::Next, Some(at)) = (go, at) {
                if let Some(f) = self.session.flight.as_mut() {
                    f.at = at;
                }
                self.stopped("step", events);
                return Ran::Paused;
            }
            if !self.release() {
                // It may have ended with a result: read on.
                continue;
            }
        }
    }

    /// A stop inside the request, named after what it stopped at.
    fn stopped(&self, reason: &'static str, events: &mut SmallVec<[Event; 4]>) {
        let mut event = Event::stopped(reason, 1);
        if let (Some(title), Some(body)) = (self.inside_title(), event.body.as_mut()) {
            body["description"] = Value::String(format!("Paused: {title}"));
        }
        events.push(event);
    }

    fn inside_title(&self) -> Option<String> {
        let s = &self.session;
        Some(match &s.flight.as_ref()?.at {
            At::Hook { title, .. } => title.clone(),
            At::Ready => "Ready to send".to_string(),
            At::Answered => match s.followed.calls.last() {
                Some(c) => format!("Response {}", c.status),
                None => "Response".to_string(),
            },
            At::Check(i, _) => {
                let check = s.followed.checks.get(*i)?;
                let fails = check.error.as_ref().map_or("", |_| " (fails)");
                format!("{}{fails}", s.check_title(check))
            }
        })
    }

    /// A step inside a capture or assert, from one filter to the next. False when the step
    /// goes further than that.
    fn step_filters(&mut self, step: Step, events: &mut SmallVec<[Event; 4]>) -> bool {
        let s = &mut self.session;
        let Some(f) = s.flight.as_mut() else {
            return false;
        };
        let At::Check(index, sub) = &f.at else {
            return false;
        };
        let Some(check) = s.followed.checks.get(*index) else {
            return false;
        };
        let ran = check.steps.iter().all(|s| s.error.is_none());
        let count = check.steps.len() + usize::from(check.predicate.is_some() && ran);
        let next = match (sub, step) {
            (None, Step::In) if !check.steps.is_empty() => 0,
            (Some(k), Step::In | Step::Over) if k + 1 < count => k + 1,
            _ => return false,
        };
        f.at = At::Check(*index, Some(next));
        s.reset_var_refs();
        self.stopped("step", events);
        true
    }

    /// Handles Step Over, Step Into and Step Out.
    pub(crate) fn step(&mut self, step: Step, events: &mut SmallVec<[Event; 4]>) {
        if self.session.failed || self.session.current_entry >= self.session.entries.len() {
            self.session.terminated = true;
            events.push(Event::terminated());
            return;
        }
        if self.step_filters(step, events) {
            return;
        }
        let in_filters = matches!(
            self.session.flight.as_ref().map(|f| &f.at),
            Some(At::Check(_, Some(_)))
        );
        let inside = self.session.flight.is_some();
        let go = match step {
            Step::In => Go::Next,
            Step::Over if inside => Go::Next,
            // Out of the filters is on to the next capture or assert.
            Step::Out if in_filters => Go::Next,
            Step::Out if !inside => return self.run_until_stop(events, true),
            _ => Go::Through,
        };
        match self.run_request(go, events) {
            Ran::Paused => {}
            Ran::Done(true) => self.pause_on_error(self.session.current_entry, events),
            Ran::Done(false) => {
                // After the last request, stop at the end of the file so its response
                // can be inspected; the next step ends the session.
                self.session.advance();
                events.push(Event::stopped("step", 1));
            }
        }
    }

    /// The frames above the request's own, innermost first.
    pub(crate) fn inside_frames(&self) -> Vec<Value> {
        let s = &self.session;
        let (Some(flight), Some(title)) = (s.flight.as_ref(), self.inside_title()) else {
            return Vec::new();
        };
        let source = s.source_json();
        // Hurl counts characters, editors UTF-16 units.
        let units = |line: usize, column: usize| {
            let text = s.content.lines().nth(line.saturating_sub(1)).unwrap_or("");
            let before = text.chars().take(column.saturating_sub(1));
            before.map(char::len_utf16).sum::<usize>() + 1
        };
        let frame = |id: i64, name: String, span: Span| {
            let mut f = serde_json::json!({
                "id": id, "name": name, "source": source,
                "line": span.line, "column": units(span.line, span.column)
            });
            if span.end_column > 0 {
                f["endLine"] = span.end_line.into();
                f["endColumn"] = units(span.end_line, span.end_column).into();
            }
            f
        };
        let line = |line: usize| Span {
            line,
            column: 1,
            ..Span::default()
        };
        match &flight.at {
            At::Hook { line: l, .. } => vec![frame(2, title, line(*l as usize))],
            At::Ready | At::Answered => {
                vec![frame(2, title, line(s.current_line() as usize))]
            }
            At::Check(i, sub) => {
                let Some(check) = s.followed.checks.get(*i) else {
                    return Vec::new();
                };
                let mut frames = Vec::new();
                if let Some(k) = sub {
                    let span = check.steps.get(*k).map(|s| s.span).or(check.predicate);
                    if let Some(span) = span {
                        frames.push(frame(3, s.source(&span), span));
                    }
                }
                frames.push(frame(2, title, line(check.span.line)));
                frames
            }
        }
    }

    /// The check the Evaluation scope shows, and how many of its steps: the one the session
    /// is paused on, or the one that failed the request.
    fn evaluated(&self) -> Option<(&CheckData, Option<usize>)> {
        let s = &self.session;
        match s.flight.as_ref().map(|f| &f.at) {
            Some(At::Check(i, sub)) => Some((s.followed.checks.get(*i)?, *sub)),
            Some(_) => None,
            None if s.failed => {
                let failed = s.followed.checks.iter().find(|c| c.error.is_some())?;
                Some((failed, None))
            }
            None => None,
        }
    }

    /// The scopes of a frame, the most relevant first.
    pub(crate) fn scopes(&self, frame: i64) -> Vec<Value> {
        let s = &self.session;
        let mut out = Vec::new();
        let mut add = |name: &str, reference: i64, hint: Option<&str>| {
            let mut scope = serde_json::json!({
                "name": name, "variablesReference": reference, "expensive": false
            });
            if let Some(h) = hint {
                scope["presentationHint"] = h.into();
            }
            out.push(scope);
        };
        if self.evaluated().is_some() && (frame != 1 || s.flight.is_none()) {
            add("Evaluation", EVALUATION_REF, Some("locals"));
        }
        if s.current_entry < s.entries.len() && !self.used_names().is_empty() {
            add("Used by This Request", USED_REF, None);
        }
        add("Captured Variables", 1, Some("locals"));
        if s.followed.request.is_some() {
            add("Request", REQUEST_REF, None);
        }
        if !s.followed.calls.is_empty() {
            add("Wire", WIRE_REF, None);
        }
        add("Response", 2, Some("registers"));
        add("Response Body", 4, Some("arguments"));
        add("Cookie Jar", JAR_REF, None);
        add("Project Variables", PROJECT_VAR_REF, None);
        out
    }

    /// Names of the variables the current request uses, in the order they appear.
    fn used_names(&self) -> Vec<String> {
        let s = &self.session;
        if s.current_entry >= s.entries.len() {
            return Vec::new();
        }
        let span = s.entry_span(s.current_entry);
        let mut names: Vec<String> = Vec::new();
        for (_, line) in s
            .content
            .lines()
            .enumerate()
            .filter(|(i, l)| span.contains(&(*i as u32)) && !l.trim_start().starts_with('#'))
        {
            for part in line.split("{{").skip(1) {
                let Some((name, _)) = part.split_once("}}") else {
                    continue;
                };
                let name = name.trim().to_string();
                if !names.contains(&name) && !["newUuid", "newDate"].contains(&name.as_str()) {
                    names.push(name);
                }
            }
        }
        names
    }

    /// The variables of a reference this module owns.
    pub(crate) fn inside_variables(&mut self, reference: i64) -> Option<Vec<Value>> {
        let plain = |name: &str, value: String| {
            serde_json::json!({
                "name": name, "value": value, "type": "string", "variablesReference": 0
            })
        };
        let pairs = |list: &[(String, String)]| -> Vec<Value> {
            let values = list.iter().map(|(_, v)| v.clone());
            numbered(list)
                .iter()
                .zip(values)
                .map(|(n, v)| plain(n, v))
                .collect()
        };
        Some(match reference {
            EVALUATION_REF => self.evaluation(),
            USED_REF => {
                let mut out = Vec::new();
                for name in self.used_names() {
                    let value = match self.session.variable(&name) {
                        Some(v) => {
                            let origin = self.session.origin(&name);
                            format!("{}  ({origin})", one_line(&v, 200))
                        }
                        None => "(not set)".to_string(),
                    };
                    let mut v = plain(&name, value);
                    v["presentationHint"] = serde_json::json!({ "attributes": ["readOnly"] });
                    v["evaluateName"] = name.into();
                    out.push(v);
                }
                out
            }
            REQUEST_REF => {
                let sent = self.session.followed.calls.first().cloned();
                let Some(r) = self.session.followed.request.clone() else {
                    return Some(Vec::new());
                };
                let mut out = vec![plain("method", r.method.clone()), plain("url", r.url)];
                let mut group = |name: &str, list: &[(String, String)], reference: i64| {
                    if !list.is_empty() {
                        out.push(serde_json::json!({
                            "name": name, "value": format!("{}", list.len()),
                            "type": "object", "variablesReference": reference
                        }));
                    }
                };
                group("headers", &r.headers, HEADERS_REF);
                group("query", &r.query, QUERY_REF);
                group("form", &r.form, FORM_REF);
                group("cookies", &r.cookies, COOKIES_REF);
                if let Some(sent) = &sent {
                    group("sent headers", &sent.request_headers, SENT_REF);
                }
                for part in &r.multipart {
                    out.push(plain("multipart", part.clone()));
                }
                if let Some(t) = &r.content_type {
                    out.push(plain("content type", t.clone()));
                }
                match &r.body {
                    Some(b) if !b.is_empty() => out.push(plain("body", b.clone())),
                    None => out.push(plain("body", format!("({}, not text)", size(r.body_size)))),
                    _ => {}
                }
                out
            }
            HEADERS_REF | QUERY_REF | FORM_REF | COOKIES_REF => {
                match &self.session.followed.request {
                    Some(r) => pairs(match reference {
                        HEADERS_REF => &r.headers,
                        QUERY_REF => &r.query,
                        FORM_REF => &r.form,
                        _ => &r.cookies,
                    }),
                    None => Vec::new(),
                }
            }
            SENT_REF => match self.session.followed.calls.first() {
                Some(c) => pairs(&c.request_headers),
                None => Vec::new(),
            },
            WIRE_REF => {
                let calls = self.session.followed.calls.clone();
                calls
                    .iter()
                    .map(|c| {
                        let fields = VarRef::Fields(call_fields(c));
                        serde_json::json!({
                            "name": format!("{} {}", c.method, path_of(&c.url)),
                            "value": format!("{} in {}", c.status, ms(c.timings.total)),
                            "type": "object",
                            "variablesReference": self.session.alloc_var_ref(fields)
                        })
                    })
                    .collect()
            }
            JAR_REF => self.jar_variables(),
            _ => match self.session.var_ref_paths.get(&reference).cloned()? {
                VarRef::Fields(fields) => pairs(&fields),
                VarRef::Value(value) => self.value_children(&value),
                VarRef::Listed(variables) => variables,
                _ => return None,
            },
        })
    }

    /// The cookies the next requests send, each with its details and what set it.
    fn jar_variables(&mut self) -> Vec<Value> {
        let cookies = self.scratch().map(|s| s.cookies()).unwrap_or_default();
        if cookies.is_empty() {
            return vec![serde_json::json!({
                "name": "(no cookies)", "value": "", "type": "string", "variablesReference": 0,
                "presentationHint": { "attributes": ["readOnly"] }
            })];
        }
        let names: Vec<_> = cookies
            .iter()
            .map(|(c, _)| (c.name.clone(), String::new()))
            .collect();
        let mut out = Vec::new();
        for (name, (c, by)) in numbered(&names).into_iter().zip(cookies) {
            let mut fields = vec![
                ("domain".to_string(), c.domain),
                ("path".to_string(), c.path),
            ];
            let expires = chrono::DateTime::from_timestamp(c.expires, 0).filter(|_| c.expires > 0);
            fields.push((
                "expires".into(),
                expires.map_or("with the session".into(), |t| {
                    t.format("%Y-%m-%d %H:%M:%S UTC").to_string()
                }),
            ));
            let flags = [
                (c.secure, "Secure"),
                (c.http_only, "HttpOnly"),
                (c.include_subdomains, "subdomains too"),
            ];
            let flags: Vec<_> = flags.iter().filter(|f| f.0).map(|f| f.1).collect();
            if !flags.is_empty() {
                fields.push(("flags".into(), flags.join(", ")));
            }
            let by = by.map_or("not known".to_string(), |by| {
                format!(
                    "{by}{}",
                    if by.earlier {
                        ", in an earlier run"
                    } else {
                        ""
                    }
                )
            });
            fields.push(("origin".into(), by));
            let value = self.session.shown(&Value::String(c.value));
            out.push(serde_json::json!({
                "name": name, "value": plain_text(&value), "type": "string",
                "variablesReference": self.session.alloc_var_ref(VarRef::Fields(fields))
            }));
        }
        out
    }

    /// Changes the value of a cookie that [`Self::jar_variables`] shows as `name`.
    fn edit_cookie(&mut self, name: &str, text: &str) -> std::result::Result<String, String> {
        if text.contains(SECRET_MASK) {
            return Err("Dots stand for a secret: leave this value as it is.".into());
        }
        if text.contains(';') || text.chars().any(char::is_control) {
            return Err("A cookie's value can't have a semicolon, tab or line break.".into());
        }
        let cookies = self.scratch()?.cookies();
        let names: Vec<_> = cookies
            .iter()
            .map(|(c, _)| (c.name.clone(), String::new()))
            .collect();
        let at = numbered(&names).iter().position(|n| n == name);
        let mut cookie = at
            .map(|i| cookies[i].0.clone())
            .ok_or("That cookie is gone.")?;
        cookie.value = text.to_string();
        self.change_cookies(&[hurl_script::CookieEdit::Set { cookie }])?;
        Ok(text.to_string())
    }

    /// Changes the cookies that the next requests send.
    pub(crate) fn change_cookies(
        &mut self,
        edits: &[hurl_script::CookieEdit],
    ) -> std::result::Result<(), String> {
        if edits.is_empty() {
            return Ok(());
        }
        let jars = self
            .scratch()?
            .change_cookies(edits)
            .map_err(|e| format!("{e:#}"))?;
        self.keep_cookies(jars);
        Ok(())
    }

    /// Hands a change of the jar to the request that is under way: Hurl has read the jar
    /// before, and writes its own when the request is done.
    pub(crate) fn keep_cookies(
        &mut self,
        (before, after): (Vec<hurl_script::JarCookie>, Vec<hurl_script::JarCookie>),
    ) {
        if let Some(f) = self.session.flight.as_mut() {
            f.reply.cookies = Some(match f.reply.cookies.take() {
                Some((first, _)) => (first, after),
                None => (before, after),
            });
        }
    }

    /// A value as a variable, which expands when it holds others.
    pub(crate) fn value_variable(&mut self, name: &str, value: &Value) -> Value {
        let holds = match value {
            Value::Array(a) => !a.is_empty(),
            Value::Object(o) => !o.is_empty(),
            _ => false,
        };
        let reference = if holds {
            self.session.alloc_var_ref(VarRef::Value(value.clone()))
        } else {
            0
        };
        serde_json::json!({
            "name": name, "value": format_json_value(value), "variablesReference": reference
        })
    }

    fn value_children(&mut self, value: &Value) -> Vec<Value> {
        match value {
            Value::Array(items) => items
                .iter()
                .enumerate()
                .map(|(i, v)| self.value_variable(&format!("[{i}]"), v))
                .collect(),
            Value::Object(items) => items
                .iter()
                .map(|(k, v)| self.value_variable(k, v))
                .collect(),
            _ => Vec::new(),
        }
    }

    /// A capture or assert, as its query, each filter and the verdict, with their values.
    fn evaluation(&mut self) -> Vec<Value> {
        let Some((check, sub)) = self.evaluated().map(|(c, s)| (c.clone(), s)) else {
            return Vec::new();
        };
        self.check_variables(&check, sub, None)
    }

    /// The steps of `check` up to `sub`, named by their text in `text` (or in the file).
    pub(crate) fn check_variables(
        &mut self,
        check: &CheckData,
        sub: Option<usize>,
        text: Option<&str>,
    ) -> Vec<Value> {
        let name = |s: &HurlDebugSession, span: &Span| match text {
            Some(t) => {
                let from = span.column.max(1) - 1;
                let to = span.end_column.max(1) - 1;
                t.chars().skip(from).take(to.saturating_sub(from)).collect()
            }
            None => s.source(span),
        };
        let plain = |name: String, value: String| serde_json::json!({ "name": name, "value": value, "variablesReference": 0 });
        let mut out = Vec::new();
        for step in check.steps.iter().take(sub.map_or(usize::MAX, |k| k + 1)) {
            let name = name(&self.session, &step.span);
            out.push(match (&step.value, &step.error) {
                (Some(v), _) => {
                    let mut var = self.value_variable(&name, v);
                    if let Some(kind) = &step.kind {
                        var["type"] = kind.clone().into();
                    }
                    var
                }
                (None, Some(e)) => plain(name, format!("failed: {e}")),
                (None, None) => plain(name, "(nothing)".to_string()),
            });
        }
        if sub.is_some_and(|k| k < check.steps.len()) {
            return out;
        }
        if let Some((actual, expected)) = &check.compared {
            out.push(plain("expected".into(), expected.clone()));
            out.push(plain("actual".into(), actual.clone()));
        }
        let verdict = match &check.error {
            None => "passed".to_string(),
            Some(e) => format!("failed: {e}"),
        };
        match (&check.predicate, check.kind.as_str()) {
            // A failed query or filter says so itself; the predicate never ran.
            (Some(_), _) if check.steps.iter().any(|s| s.error.is_some()) => {}
            (Some(p), _) => out.push(plain(name(&self.session, p), verdict)),
            (None, "capture") => {
                if let (Some(n), None) = (&check.name, &check.error) {
                    let value = check.steps.last().and_then(|s| s.value.clone());
                    out.push(self.value_variable(n, &value.unwrap_or(Value::Null)));
                } else if check.steps.iter().all(|s| s.error.is_none()) {
                    out.push(plain("result".into(), verdict));
                }
            }
            _ => out.push(plain("result".into(), verdict)),
        }
        out
    }

    /// Handles setVariable: a variable for what runs next, or a part of the request that is
    /// about to be sent.
    pub(crate) fn handle_set_variable(&mut self, request: &Request) -> Response {
        let args = request.arguments.as_ref();
        let text = |key: &str| {
            args.and_then(|a| a.get(key))
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string()
        };
        let reference = args
            .and_then(|a| a.get("variablesReference"))
            .and_then(Value::as_i64)
            .unwrap_or(0);
        let (name, value) = (text("name"), text("value"));
        let result = match reference {
            1 | PROJECT_VAR_REF => self.set_variable(&name, &value),
            REQUEST_REF | HEADERS_REF | QUERY_REF | FORM_REF | COOKIES_REF => {
                self.edit_request(reference, &name, &value)
            }
            JAR_REF => self.edit_cookie(&name, &value),
            _ => Err("This value can't be changed.".to_string()),
        };
        match result {
            Ok(shown) => Response::success(
                request.seq,
                Some(serde_json::json!({ "value": shown, "variablesReference": 0 })),
            ),
            Err(message) => Response::error(request.seq, message),
        }
    }

    /// Sets a variable for the requests that follow; returns how it shows.
    pub(crate) fn set_variable(
        &mut self,
        name: &str,
        text: &str,
    ) -> std::result::Result<String, String> {
        if self.session.is_secret(name) {
            return Err(format!("{name} is a secret, which can't be changed here."));
        }
        if name.starts_with('(') {
            return Err("There is no variable to change.".to_string());
        }
        if hurl_runner::dotenv::RESERVED.contains(&name) {
            return Err(format!(
                "{name} is a Hurl function, so no variable can have that name."
            ));
        }
        // `"7"` in quotes stays text, as in a .env file.
        let value = match serde_json::from_str::<Value>(text) {
            Ok(v @ (Value::String(_) | Value::Number(_) | Value::Bool(_))) => v,
            _ => Value::String(text.to_string()),
        };
        self.keep_variable(name, value.clone(), "set in the debugger")?;
        Ok(plain_text(&value))
    }

    /// Hands a variable to the requests that follow.
    pub(crate) fn keep_variable(
        &mut self,
        name: &str,
        value: Value,
        origin: &str,
    ) -> std::result::Result<(), String> {
        match self.session.flight.as_mut() {
            Some(f) => {
                f.reply.vars.insert(name.to_string(), value.clone());
                // Not a secret any more, but its old value stays redacted.
                if let Some(old) = f.reply.secrets.remove(name) {
                    let former = format!("{}{name}", hurl_script::FORMER_SECRET);
                    f.reply.secrets.insert(former, old);
                }
            }
            None => {
                let runner = self.session.runner().map_err(|e| format!("{e:#}"))?;
                runner.set_variable(name, value.clone());
                let scratch = runner.scratch();
                self.session.scratch = Some(scratch);
            }
        }
        self.session.learn(name, value, origin.to_string());
        Ok(())
    }

    /// Hands secrets that a request of the console captured to the requests that follow.
    pub(crate) fn keep_secrets(
        &mut self,
        secrets: &BTreeMap<String, String>,
    ) -> std::result::Result<(), String> {
        match self.session.flight.as_mut() {
            Some(f) => f.reply.secrets.extend(secrets.clone()),
            None => {
                let runner = self.session.runner().map_err(|e| format!("{e:#}"))?;
                runner.take_secrets(secrets);
                let scratch = runner.scratch();
                self.session.scratch = Some(scratch);
            }
        }
        if let Some(s) = self.session.scratch.as_mut() {
            for (name, value) in secrets {
                s.add_secret(name, value);
            }
        }
        for (name, value) in secrets {
            if !name.starts_with(hurl_script::FORMER_SECRET) {
                let origin = "captured in the Debug Console".to_string();
                self.session.learn(name, value.clone().into(), origin);
            }
        }
        Ok(())
    }

    fn edit_request(
        &mut self,
        reference: i64,
        name: &str,
        text: &str,
    ) -> std::result::Result<String, String> {
        let ready = matches!(self.session.flight.as_ref(), Some(f) if f.at == At::Ready);
        if !ready {
            return Err("The request is already sent. Step into the next one to change it before it goes out.".into());
        }
        if text.contains(SECRET_MASK) {
            return Err(
                "Dots stand for a secret: write it as {{name}}, or leave this value as it is."
                    .into(),
            );
        }
        // Templates work here as in the file.
        let (vars, secrets) = self.session.known_variables();
        let render = |reveal| {
            if text.contains("{{") {
                hurl_embedded::inspect::render(text, &vars, &secrets, reveal)
            } else {
                Ok(text.to_string())
            }
        };
        let (value, shown) = (render(true)?, render(false)?);
        if reference != REQUEST_REF && value.contains(['\r', '\n']) {
            return Err("This value has to stay on one line.".into());
        }
        let Some(request) = self.session.followed.request.as_mut() else {
            return Err("There is no request to change.".into());
        };
        let edit = if reference == REQUEST_REF {
            match name {
                "method" => {
                    let known = !value.is_empty()
                        && value.bytes().all(|b| b.is_ascii_uppercase() || b == b'-');
                    if !known {
                        return Err("A method is a word in capitals, such as POST.".into());
                    }
                    request.method = shown.clone();
                    Edit::Method { value }
                }
                "url" => {
                    if !value.starts_with("http://") && !value.starts_with("https://") {
                        return Err("A URL starts with http:// or https://.".into());
                    }
                    request.url = shown.clone();
                    Edit::Url { value }
                }
                "body" if request.body.is_some() => {
                    request.body_size = value.len();
                    request.body = Some(shown.clone());
                    Edit::Body { value }
                }
                _ => return Err(format!("{name} can't be changed here.")),
            }
        } else {
            let list = match reference {
                HEADERS_REF => &mut request.headers,
                QUERY_REF => &mut request.query,
                FORM_REF => &mut request.form,
                _ => &mut request.cookies,
            };
            let index = numbered(list)
                .iter()
                .position(|n| n == name)
                .ok_or_else(|| format!("There is no {name} to change."))?;
            list[index].1 = shown.clone();
            match reference {
                HEADERS_REF => Edit::Header { index, value },
                QUERY_REF => Edit::Query { index, value },
                FORM_REF => Edit::Form { index, value },
                _ => Edit::Cookie { index, value },
            }
        };
        if let Some(f) = self.session.flight.as_mut() {
            f.reply.edits.push(edit);
        }
        Ok(shown)
    }
}
