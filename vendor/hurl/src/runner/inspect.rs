/*
 * Part of hurl-tools: not in the upstream hurl crate.
 *
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 *
 *          http://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 *
 */
//! Lets a debugger follow a request through the engine: the final request before it is
//! sent (which it may change), the connection, and each capture and assert with the value
//! after every filter.
//!
//! An [`Observer`] is set for the current thread. Without one, nothing here runs.
use std::cell::RefCell;
use std::str::FromStr;

use hurl_core::ast::{Assert, Capture, Filter, Query, Response as ResponseSpec, SourceInfo, Template};

use crate::http;
use crate::http::{Body, Call, Header, HeaderVec, Method, Param, RequestCookie, RequestSpec, Url};
use crate::util::path::ContextDir;

use super::assert::eval_explicit_assert;
use super::cache::BodyCache;
use super::capture::eval_capture;
use super::error::{RunnerError, RunnerErrorKind};
use super::filter::{FilterOptions, eval_filters};
use super::query::{QueryOptions, eval_query};
use super::response::{eval_asserts, eval_version_status_asserts};
use super::result::AssertResult;
use super::template::eval_template;
use super::value::Value;
use super::variable::VariableSet;

/// Follows the requests that run on this thread.
pub trait Observer {
    /// The request with its variables filled in, about to be sent. Changes to it are sent.
    fn request(&mut self, request: &mut Draft, variables: &VariableSet);
    /// A line of libcurl's own log.
    fn wire(&mut self, text: &str);
    /// A request was answered: one call per redirect.
    fn call(&mut self, call: &Call);
    /// The final response, with its captures and asserts evaluated step by step.
    fn response(&mut self, calls: &[Call], checks: &[Check], variables: &VariableSet);
}

thread_local! {
    static OBSERVER: RefCell<Option<Box<dyn Observer>>> = const { RefCell::new(None) };
}

/// Sets this thread's observer, or removes it.
pub fn set_observer(observer: Option<Box<dyn Observer>>) {
    OBSERVER.with(|o| *o.borrow_mut() = observer);
}

fn observe(f: impl FnOnce(&mut dyn Observer)) {
    OBSERVER.with(|o| {
        if let Some(observer) = o.borrow_mut().as_mut() {
            f(observer.as_mut());
        }
    });
}

fn observed() -> bool {
    OBSERVER.with(|o| o.borrow().is_some())
}

/// A request about to be sent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Draft {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    /// `[Query]` parameters, sent in addition to the URL's own.
    pub query: Vec<(String, String)>,
    pub form: Vec<(String, String)>,
    /// `[Multipart]` parts as text. Changes to them are ignored.
    pub multipart: Vec<String>,
    pub cookies: Vec<(String, String)>,
    pub body: Vec<u8>,
    /// Content type set by the kind of body, when no header sets one.
    pub content_type: Option<String>,
}

impl Draft {
    fn new(spec: &RequestSpec) -> Self {
        let params = |list: &[Param]| {
            list.iter()
                .map(|p| (p.name.clone(), p.value.clone()))
                .collect()
        };
        Draft {
            method: spec.method.to_string(),
            url: spec.url.raw(),
            headers: spec
                .headers
                .iter()
                .map(|h| (h.name.clone(), h.value.clone()))
                .collect(),
            query: params(&spec.querystring),
            form: params(&spec.form),
            multipart: spec.multipart.iter().map(ToString::to_string).collect(),
            cookies: spec
                .cookies
                .iter()
                .map(|c| (c.name.clone(), c.value.clone()))
                .collect(),
            body: spec.body.bytes(),
            content_type: spec.implicit_content_type.clone(),
        }
    }

    /// Puts what changed since `before` into `spec`.
    fn apply(self, before: &Draft, spec: &mut RequestSpec) -> Result<(), http::HttpError> {
        let params = |list: Vec<(String, String)>| {
            list.into_iter()
                .map(|(name, value)| Param { name, value })
                .collect()
        };
        if self.url != before.url {
            spec.url = Url::from_str(&self.url)?;
        }
        if self.method != before.method {
            spec.method = Method(self.method);
        }
        if self.headers != before.headers {
            let mut headers = HeaderVec::new();
            for (name, value) in &self.headers {
                headers.push(Header::new(name, value));
            }
            spec.headers = headers;
        }
        if self.query != before.query {
            spec.querystring = params(self.query);
        }
        if self.form != before.form {
            spec.form = params(self.form);
        }
        if self.cookies != before.cookies {
            spec.cookies = self
                .cookies
                .into_iter()
                .map(|(name, value)| RequestCookie { name, value })
                .collect();
        }
        if self.body != before.body {
            spec.body = match String::from_utf8(self.body) {
                Ok(text) => Body::Text(text),
                Err(e) => Body::Binary(e.into_bytes()),
            };
        }
        Ok(())
    }
}

/// What a [`Check`] looks at.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CheckKind {
    /// The `HTTP 200` line.
    Status,
    Capture,
    /// A header written below the `HTTP` line.
    Header,
    /// A body written in the response section.
    Body,
    Assert,
}

/// One step of evaluating a capture or an assert: its query, then each filter.
#[derive(Clone, Debug)]
pub struct CheckStep {
    pub source_info: SourceInfo,
    /// `None`: the query or filter found nothing.
    pub result: Result<Option<Value>, RunnerError>,
}

/// A capture or an assert, evaluated.
#[derive(Clone, Debug)]
pub struct Check {
    pub kind: CheckKind,
    pub source_info: SourceInfo,
    /// The variable a capture sets.
    pub name: Option<String>,
    /// A capture marked `redact`: its values are secret.
    pub redacted: bool,
    pub steps: Vec<CheckStep>,
    /// Where an assert's predicate is.
    pub predicate: Option<SourceInfo>,
    /// Actual and expected values of the checks written without a query.
    pub compared: Option<(String, String)>,
    pub errors: Vec<RunnerError>,
}

impl Check {
    fn new(kind: CheckKind, source_info: SourceInfo) -> Self {
        Check {
            kind,
            source_info,
            name: None,
            redacted: false,
            steps: vec![],
            predicate: None,
            compared: None,
            errors: vec![],
        }
    }
}

/// Evaluates `query`, then `filters` one at a time, up to the first that fails.
fn steps(
    query: &Query,
    filters: &[&Filter],
    in_assert: bool,
    responses: &[&http::Response],
    variables: &VariableSet,
    cache: &mut BodyCache,
    options: &QueryOptions,
) -> Vec<CheckStep> {
    let mut steps = vec![CheckStep {
        source_info: query.source_info,
        result: eval_query(query, variables, responses, cache, options),
    }];
    let filter_options = FilterOptions {
        use_jsonpath_coercion: options.use_jsonpath_coercion,
    };
    for filter in filters {
        let result = match &steps[steps.len() - 1].result {
            Ok(Some(value)) => {
                eval_filters(&[*filter], value, variables, in_assert, &filter_options)
            }
            Ok(None) => Err(RunnerError::new(
                filter.source_info,
                RunnerErrorKind::FilterMissingInput,
                in_assert,
            )),
            Err(_) => break,
        };
        steps.push(CheckStep {
            source_info: filter.source_info,
            result,
        });
    }
    steps
}

/// Evaluates a capture step by step, without setting its variable.
pub fn check_capture(
    capture: &Capture,
    responses: &[&http::Response],
    variables: &VariableSet,
    cache: &mut Cache,
    use_jsonpath_coercion: bool,
) -> (Check, Option<Value>) {
    let options = QueryOptions {
        use_jsonpath_coercion,
    };
    let filters = capture.filters.iter().map(|(_, f)| f).collect::<Vec<_>>();
    let mut check = Check::new(CheckKind::Capture, capture.name.source_info);
    check.name = eval_template(&capture.name, variables).ok();
    check.redacted = capture.redacted;
    check.steps = steps(
        &capture.query,
        &filters,
        false,
        responses,
        variables,
        &mut cache.0,
        &options,
    );
    // The engine's own verdict.
    match eval_capture(capture, variables, responses, &mut cache.0, &options) {
        Ok(result) => (check, Some(result.value)),
        Err(e) => {
            check.errors.push(e);
            (check, None)
        }
    }
}

/// Evaluates an assert step by step.
pub fn check_assert(
    assert: &Assert,
    responses: &[&http::Response],
    variables: &VariableSet,
    cache: &mut Cache,
    context_dir: &ContextDir,
    use_jsonpath_coercion: bool,
) -> Check {
    let options = QueryOptions {
        use_jsonpath_coercion,
    };
    let filters = assert.filters.iter().map(|(_, f)| f).collect::<Vec<_>>();
    let mut check = Check::new(CheckKind::Assert, assert.query.source_info);
    check.steps = steps(
        &assert.query,
        &filters,
        true,
        responses,
        variables,
        &mut cache.0,
        &options,
    );
    check.predicate = Some(assert.predicate.predicate_func.source_info);
    let result = eval_explicit_assert(
        assert,
        variables,
        responses,
        &mut cache.0,
        context_dir,
        &options,
    );
    check.errors.extend(result.to_runner_error());
    check
}

/// The response body, parsed once for several checks.
#[derive(Default)]
pub struct Cache(BodyCache);

/// Fills in a template's variables.
pub fn render(template: &Template, variables: &VariableSet) -> Result<String, RunnerError> {
    eval_template(template, variables)
}

/// Evaluates everything a response is checked for, in the engine's order.
fn checks(
    spec: &ResponseSpec,
    responses: &[&http::Response],
    variables: &VariableSet,
    context_dir: &ContextDir,
    use_jsonpath_coercion: bool,
    no_assert: bool,
) -> (Vec<Check>, VariableSet) {
    let mut variables = variables.clone();
    let mut checks = vec![];
    let mut cache = Cache::default();
    let last = responses[responses.len() - 1];

    if !no_assert {
        let mut check = Check::new(CheckKind::Status, spec.version.source_info);
        for result in eval_version_status_asserts(spec, last) {
            if let AssertResult::ImplicitStatus {
                actual, expected, ..
            } = &result
            {
                check.compared = Some((actual.to_string(), expected.to_string()));
            }
            check.errors.extend(result.to_runner_error());
        }
        let failed = !check.errors.is_empty();
        checks.push(check);
        if failed {
            return (checks, variables);
        }
    }

    for capture in spec.captures() {
        let (mut check, value) =
            check_capture(capture, responses, &variables, &mut cache, use_jsonpath_coercion);
        match (value, check.name.clone()) {
            (Some(Value::String(secret)), Some(name)) if capture.redacted => {
                variables.insert_secret(name, secret);
            }
            (Some(value), _) if capture.redacted => {
                check.errors.push(RunnerError::new(
                    capture.name.source_info,
                    RunnerErrorKind::UnsupportedSecretType(value.kind().to_string()),
                    false,
                ));
            }
            (Some(value), Some(name)) => variables.insert(name, value),
            _ => {}
        }
        let failed = !check.errors.is_empty();
        checks.push(check);
        if failed {
            return (checks, variables);
        }
    }

    if no_assert {
        return (checks, variables);
    }
    let options = QueryOptions {
        use_jsonpath_coercion,
    };
    // Headers and the body, which have no query: the engine compares them whole.
    let mut implicit = spec.clone();
    implicit
        .sections
        .retain(|s| !matches!(s.value, hurl_core::ast::SectionValue::Asserts(_)));
    for result in eval_asserts(
        &implicit,
        &variables,
        responses,
        &mut cache.0,
        context_dir,
        &options,
    ) {
        let mut check = match &result {
            AssertResult::ImplicitHeader {
                actual,
                expected,
                source_info,
            } => {
                let mut c = Check::new(CheckKind::Header, *source_info);
                c.compared = actual
                    .as_ref()
                    .ok()
                    .map(|a| (a.clone(), expected.clone()));
                c
            }
            AssertResult::ImplicitBody {
                actual,
                expected,
                source_info,
            } => {
                let mut c = Check::new(CheckKind::Body, *source_info);
                if let (Ok(a), Ok(e)) = (actual, expected) {
                    c.compared = Some((a.to_string(), e.to_string()));
                }
                c
            }
            _ => continue,
        };
        check.errors.extend(result.to_runner_error());
        checks.push(check);
    }
    for assert in spec.asserts() {
        checks.push(check_assert(
            assert,
            responses,
            &variables,
            &mut cache,
            context_dir,
            use_jsonpath_coercion,
        ));
    }
    (checks, variables)
}

/// Shows `spec` to the observer and takes its changes.
pub(crate) fn before_request(
    spec: &mut RequestSpec,
    variables: &VariableSet,
) -> Result<(), http::HttpError> {
    if !observed() {
        return Ok(());
    }
    let before = Draft::new(spec);
    let mut draft = before.clone();
    observe(|o| o.request(&mut draft, variables));
    draft.apply(&before, spec)
}

pub(crate) fn on_wire(data: &[u8]) {
    observe(|o| o.wire(String::from_utf8_lossy(data).trim_end()));
}

pub(crate) fn on_call(call: &Call) {
    observe(|o| o.call(call));
}

pub(crate) fn on_response(
    spec: Option<&ResponseSpec>,
    calls: &[Call],
    variables: &VariableSet,
    context_dir: &ContextDir,
    use_jsonpath_coercion: bool,
    no_assert: bool,
) {
    if !observed() {
        return;
    }
    let responses = calls.iter().map(|c| &c.response).collect::<Vec<_>>();
    let (checks, variables) = match spec {
        Some(spec) => checks(
            spec,
            &responses,
            variables,
            context_dir,
            use_jsonpath_coercion,
            no_assert,
        ),
        None => (vec![], variables.clone()),
    };
    observe(|o| o.response(calls, &checks, &variables));
}
