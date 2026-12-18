//! The MCP server: tools over the project model, the runner and the language server.

use crate::audit;
use crate::insight;
use crate::policy::{Mutating, Policy};
use crate::project::{self, display_path, Project};
use crate::runs::{self, Plan, RunSpec, Selection};
use crate::{Options, Tier};
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::tool::{InputResponses, RequestState};
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::*;
use rmcp::service::{ElicitationError, RequestContext, RoleServer};
use rmcp::{tool, tool_handler, tool_router, ErrorData, ServerHandler};
use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::{json, Value};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// How long a person has to answer an approval question.
const APPROVAL_TTL: Duration = Duration::from_secs(15 * 60);

#[derive(Clone)]
pub struct HurlMcp {
    root: PathBuf,
    exe: PathBuf,
    /// Approvals asked for with a multi round-trip request: handle → (plan fingerprint, asked at).
    pending: Arc<Mutex<HashMap<String, (u64, Instant)>>>,
    /// One scratch run at a time per server (they share a file).
    scratch: Arc<tokio::sync::Mutex<()>>,
    tool_router: ToolRouter<Self>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ProjectArgs {
    /// A project folder (relative to the served folder). Omit for every project.
    pub project: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ListArgs {
    /// A project folder (relative to the served folder). Omit for every project.
    pub project: Option<String>,
    /// Only requests whose file, URL, method or `# @name` contains this (any case).
    pub filter: Option<String>,
    /// Only requests whose latest result is `failed`, `passed` or `notRun`.
    pub status: Option<String>,
    /// Skip this many requests (from `nextOffset`).
    pub offset: Option<usize>,
    /// The most requests to return (default 100).
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct HistoryArgs {
    /// The .hurl file, relative to the served folder.
    pub file: String,
    /// With `compare`: the request at (or containing) this 1-based line.
    pub line: Option<u32>,
    /// With `compare`: the request with this `# @name`.
    pub name: Option<String>,
    /// Compare one request between two runs instead of listing runs.
    pub compare: Option<bool>,
    /// With `compare`: the two run ids, older first (default: the latest two).
    pub runs: Option<Vec<String>>,
    /// How many runs to list, newest first (default 10).
    pub limit: Option<usize>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct GraphArgs {
    /// A .hurl file: its requests, the values passed between them, hooks, cookies and
    /// inputs. Omit for the project-wide variable table.
    pub file: Option<String>,
    /// A project folder, for the project-wide table (default: every project).
    pub project: Option<String>,
    /// Profile whose variables count as definitions.
    pub profile: Option<String>,
    /// Project-wide: only this variable's producers and readers.
    pub variable: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ReferenceArgs {
    /// One kind: queries, predicates, filters, options, functions, sections or multiline.
    pub kind: Option<String>,
    /// A keyword, such as jsonpath, isUuid, toDate, retry, [Asserts] or newUuid.
    pub name: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SchemaArgs {
    /// The .hurl file of the request.
    pub file: Option<String>,
    /// The request at (or containing) this 1-based line.
    pub line: Option<u32>,
    /// The request with this `# @name`.
    pub name: Option<String>,
    /// Instead of a file: the method, such as POST.
    pub method: Option<String>,
    /// Instead of a file: the URL or path, such as {{host}}/users/42.
    pub url: Option<String>,
    /// With method and url: the project folder (default: the first one).
    pub project: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct AuthArgs {
    /// `status` (default): the auth method and the token's state, never the token.
    /// `login`: start a sign-in for the person (browser or device code).
    pub action: Option<String>,
    /// The project folder (default: the first one).
    pub project: Option<String>,
    /// Profile whose auth to use.
    pub profile: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SyncArgs {
    /// The project folder (default: the first one).
    pub project: Option<String>,
    /// Apply the plan (asks the person first). Default false: only show it.
    pub apply: Option<bool>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct FileArgs {
    /// The .hurl file, relative to the served folder.
    pub file: String,
    /// Only the request at (or containing) this 1-based line.
    pub line: Option<u32>,
    /// Only the request with this `# @name`.
    pub name: Option<String>,
    /// `summary`, `normal` (default) or `full`. See hurl_run.
    pub detail: Option<runs::Detail>,
    /// A JSONPath into JSON bodies, such as `$.items[0].id`: return only that part.
    pub select: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct CheckArgs {
    /// The .hurl file to check, relative to the served folder. With `text`, the path the
    /// text is checked as (it need not exist yet; default `draft.hurl`).
    pub file: Option<String>,
    /// Hurl text to check instead of the file's saved content, such as a draft.
    pub text: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RunArgs {
    /// The .hurl file to run, relative to the served folder.
    pub file: String,
    /// Run only the request at (or containing) this 1-based line.
    pub line: Option<u32>,
    /// Run only the request with this `# @name`.
    pub name: Option<String>,
    /// With `line` or `name`: also run every request before it, so the captures it
    /// needs are set. Default false.
    pub through: Option<bool>,
    /// Profile from .hurl/settings.json (`hurl_project` lists them).
    pub profile: Option<String>,
    /// Extra variables for this run, by name.
    pub variables: Option<BTreeMap<String, String>>,
    /// Show what would be sent, and whether it needs approval, without sending anything.
    #[serde(alias = "dry_run")]
    pub dry_run: Option<bool>,
    /// How much of each response comes back: `summary` (status, captures, failed
    /// asserts; responses only for failures), `normal` (default: also the body and key
    /// headers), `full` (every header).
    pub detail: Option<runs::Detail>,
    /// A JSONPath into JSON bodies, such as `$.items[0].id` or `$..name`: return only
    /// that part instead of the body.
    pub select: Option<String>,
}

#[derive(Debug, Deserialize, JsonSchema)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct SendArgs {
    /// Hurl text: one or more requests with their asserts and captures.
    pub text: String,
    /// The project folder whose settings, profiles and variables apply (relative to the
    /// served folder). Default: the served folder's nearest project.
    pub project: Option<String>,
    /// Profile from .hurl/settings.json.
    pub profile: Option<String>,
    /// Extra variables for this run, by name.
    pub variables: Option<BTreeMap<String, String>>,
    /// Show what would be sent without sending anything.
    #[serde(alias = "dry_run")]
    pub dry_run: Option<bool>,
    /// How much of each response comes back: `summary` (status, captures, failed
    /// asserts; responses only for failures), `normal` (default: also the body and key
    /// headers), `full` (every header).
    pub detail: Option<runs::Detail>,
    /// A JSONPath into JSON bodies, such as `$.items[0].id` or `$..name`: return only
    /// that part instead of the body.
    pub select: Option<String>,
}

/// The answer to "send requests that change data?".
#[derive(Debug, Deserialize, serde::Serialize, JsonSchema)]
pub struct Approval {
    /// Send the requests listed in the message.
    pub approve: bool,
}
rmcp::elicit_safe!(Approval);

/// A result as compact JSON without null fields: agents read it as well as indented
/// JSON, for about a third fewer tokens.
fn text_result(mut value: Value) -> CallToolResult {
    prune(&mut value);
    CallToolResult::success(vec![ContentBlock::text(
        serde_json::to_string(&value).unwrap_or_default(),
    )])
}

/// A tool's input schema with what costs tokens and tells a model nothing taken out:
/// `$schema`, `format` and `minimum: 0` on counts, `null` in optional types (an omitted
/// argument is how a model leaves one out), and local `$ref`s put inline.
fn compact_schema(schema: &mut Value) {
    let defs = schema
        .as_object_mut()
        .and_then(|o| o.remove("$defs"))
        .unwrap_or(Value::Null);
    if let Some(o) = schema.as_object_mut() {
        o.remove("$schema");
    }
    fn walk(v: &mut Value, defs: &Value) {
        match v {
            Value::Object(o) => {
                // `anyOf: [{$ref}, {type: null}]` (an optional enum) becomes the enum.
                if let Some(Value::Array(any)) = o.get("anyOf") {
                    let real: Vec<&Value> =
                        any.iter().filter(|x| x["type"] != json!("null")).collect();
                    if real.len() == 1 && real.len() < any.len() {
                        let inner = real[0].clone();
                        o.remove("anyOf");
                        if let Value::Object(i) = inner {
                            for (k, x) in i {
                                o.entry(k).or_insert(x);
                            }
                        }
                    }
                }
                if let Some(r) = o.remove("$ref") {
                    let name = r.as_str().unwrap_or("").rsplit('/').next().unwrap_or("");
                    if let Value::Object(d) = &defs[name] {
                        for (k, x) in d {
                            o.entry(k.clone()).or_insert(x.clone());
                        }
                    }
                }
                if let Some(Value::Array(types)) = o.get("type") {
                    let real: Vec<Value> = types.iter().filter(|t| *t != "null").cloned().collect();
                    if real.len() == 1 {
                        o.insert("type".into(), real[0].clone());
                    }
                }
                o.remove("format");
                if o.get("minimum") == Some(&json!(0)) {
                    o.remove("minimum");
                }
                if let Some(Value::String(d)) = o.get_mut("description") {
                    *d = d.split_whitespace().collect::<Vec<_>>().join(" ");
                }
                // `oneOf` of documented constants (an enum with doc comments): one enum.
                if let Some(Value::Array(one)) = o.get("oneOf") {
                    let consts: Option<Vec<Value>> =
                        one.iter().map(|x| x.get("const").cloned()).collect();
                    if let Some(c) = consts {
                        o.remove("oneOf");
                        o.insert("enum".into(), Value::Array(c));
                        o.insert("type".into(), json!("string"));
                    }
                }
                o.values_mut().for_each(|x| walk(x, defs));
            }
            Value::Array(a) => a.iter_mut().for_each(|x| walk(x, defs)),
            _ => {}
        }
    }
    walk(schema, &defs);
}

/// Drops null fields of objects, at any depth (array items stay, so indexes hold).
fn prune(v: &mut Value) {
    match v {
        Value::Object(o) => {
            o.retain(|_, x| !x.is_null());
            o.values_mut().for_each(prune);
        }
        Value::Array(a) => a.iter_mut().for_each(prune),
        _ => {}
    }
}

fn error_result(message: impl Into<String>) -> CallToolResult {
    CallToolResult::error(vec![ContentBlock::text(message.into())])
}

fn respond(r: impl Into<CallToolResponse>) -> Consent {
    Consent::Respond(Box::new(r.into()))
}

/// Outcome of asking for approval.
enum Consent {
    Approved,
    Declined,
    /// Answer the call with this (an input request, or why approval can't be asked).
    Respond(Box<CallToolResponse>),
}

#[tool_router]
impl HurlMcp {
    pub fn new(opts: &Options) -> Self {
        let mut router = Self::tool_router();
        if opts.tools == Tier::Read {
            router.remove_route("hurl_run");
            router.remove_route("hurl_send");
            router.remove_route("hurl_sync");
            router.remove_route("hurl_auth");
        }
        for route in router.map.values_mut() {
            let mut schema = Value::Object((*route.attr.input_schema).clone());
            compact_schema(&mut schema);
            if let Value::Object(o) = schema {
                route.attr.input_schema = Arc::new(o);
            }
        }
        Self {
            root: opts.root.clone(),
            exe: opts.exe.clone(),
            pending: Arc::default(),
            scratch: Arc::default(),
            tool_router: router,
        }
    }

    #[tool(
        description = "Call this first. The Hurl projects here: workspace levels, profiles, variables (sensitive ones hidden), secret names, auth method, .hurl files, and the agent policy per profile (allowed hosts, routes, whether requests that change data need approval).",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn hurl_project(
        &self,
        Parameters(args): Parameters<ProjectArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let dirs = match &args.project {
            Some(p) => match self.resolve(p) {
                Ok(d) => vec![d],
                Err(e) => return Ok(error_result(e)),
            },
            None => project::find_projects(&self.root),
        };
        let projects: Vec<Value> = dirs
            .iter()
            .map(|d| Project::load(d).summary(&self.root))
            .collect();
        Ok(text_result(json!({
            "root": self.root.display().to_string(),
            "projects": projects,
        })))
    }

    #[tool(
        description = "List the requests in the project's .hurl files: file, line, method, URL, `# @name`, whether hooks run, and the latest result (status, ok, when). Narrow with `filter` (text) or `status` (failed, passed, notRun); pages of 100 (`offset`).",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn hurl_list_requests(
        &self,
        Parameters(args): Parameters<ListArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let dirs = match &args.project {
            Some(p) => match self.resolve(p) {
                Ok(d) => vec![d],
                Err(e) => return Ok(error_result(e)),
            },
            None => project::find_projects(&self.root),
        };
        if let Some(st) = &args.status {
            if !matches!(st.as_str(), "failed" | "passed" | "notRun") {
                return Ok(error_result("status is `failed`, `passed` or `notRun`"));
            }
        }
        let needle = args.filter.as_deref().map(str::to_lowercase);
        let offset = args.offset.unwrap_or(0);
        let limit = args.limit.unwrap_or(100).clamp(1, 500);
        let mut total = 0usize;
        let mut files = Vec::new();
        for dir in dirs {
            let project = Project::load(&dir);
            let scripts =
                serde_json::from_value(project.settings["scripts"].clone()).unwrap_or_default();
            for f in project::hurl_files(&dir) {
                let rel = display_path(&f, &self.root);
                let content = std::fs::read_to_string(&f).unwrap_or_default();
                let cache = read_cache(&dir, &f);
                let cached = |line: u32| {
                    cache["entries"]
                        .as_array()
                        .and_then(|es| es.iter().find(|e| e["line"].as_u64() == Some(line as u64)))
                };
                let Some(entries) = hurl_runner::hooks::entry_hooks(&content, &scripts) else {
                    if needle
                        .as_ref()
                        .is_none_or(|n| rel.to_lowercase().contains(n))
                        && args.status.is_none()
                    {
                        total += 1;
                        if total > offset && total <= offset + limit {
                            files.push(json!({
                                "file": rel,
                                "parseError": hurl_runner::hooks::parse_error(&content),
                            }));
                        }
                    }
                    continue;
                };
                let mut requests = Vec::new();
                for e in &entries {
                    let c = cached(e.line);
                    let state = match c.map(|c| c["success"] == json!(true)) {
                        None => "notRun",
                        Some(true) => "passed",
                        Some(false) => "failed",
                    };
                    if args.status.as_deref().is_some_and(|s| s != state) {
                        continue;
                    }
                    if let Some(n) = &needle {
                        let hay = format!(
                            "{rel} {} {} {}",
                            e.method,
                            e.url,
                            e.name.as_deref().unwrap_or("")
                        )
                        .to_lowercase();
                        if !hay.contains(n) {
                            continue;
                        }
                    }
                    total += 1;
                    if total <= offset || total > offset + limit {
                        continue;
                    }
                    let mut r =
                        json!({"line": e.line, "method": e.method, "url": e.url, "name": e.name});
                    if !e.before.is_empty() || !e.after.is_empty() || !e.on_error.is_empty() {
                        r["hooks"] = json!(true);
                    }
                    if let Some(c) = c {
                        r["last"] = json!({"ok": c["success"], "status": c["status"], "at": cache["timestamp"]});
                    }
                    requests.push(r);
                }
                if !requests.is_empty() {
                    files.push(json!({"file": rel, "requests": requests}));
                }
            }
        }
        let mut out = json!({"files": files, "total": total});
        if total > offset + limit {
            out["nextOffset"] = json!(offset + limit);
        }
        Ok(text_result(out))
    }

    #[tool(
        description = "Check a .hurl file or drafted Hurl text like the editor does: parse errors, undefined variables, bodies against the project's JSON schemas, hook problems, and .hurl/ configuration problems. Use before running new or edited requests.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn hurl_check(
        &self,
        Parameters(args): Parameters<CheckArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let file = match (&args.file, &args.text) {
            (Some(f), _) => f.clone(),
            (None, Some(_)) => "draft.hurl".to_string(),
            (None, None) => return Ok(error_result("pass `file`, `text`, or both")),
        };
        let path = match self.resolve_new(&file) {
            Ok(p) => p,
            Err(e) => return Ok(error_result(e)),
        };
        let text = match &args.text {
            Some(t) => t.clone(),
            None => match std::fs::read_to_string(&path) {
                Ok(t) => t,
                Err(e) => return Ok(error_result(format!("can't read {file}: {e}"))),
            },
        };
        let dir = project::project_of(&path, &self.root);
        let findings = hurl_lsp::diagnose(&dir, &path, &text).await;
        let config = tokio::process::Command::new(&self.exe)
            .args(["check", "--json", "--root"])
            .arg(&dir)
            .stdin(std::process::Stdio::null())
            .output()
            .await
            .ok()
            .and_then(|o| serde_json::from_slice::<Value>(&o.stdout).ok())
            .unwrap_or(Value::Null);
        Ok(text_result(json!({
            "file": display_path(&path, &self.root),
            "problems": findings,
            "configProblems": config,
        })))
    }

    #[tool(
        description = "Past runs of a .hurl file (when, from editor, CLI or agent, pass or fail per request), or with `compare: true` what changed for one request between two runs: status, timing, headers, JSON body paths. Sends nothing.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn hurl_history(
        &self,
        Parameters(args): Parameters<HistoryArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let path = match self.resolve(&args.file) {
            Ok(p) => p,
            Err(e) => return Ok(error_result(e)),
        };
        let dir = project::project_of(&path, &self.root);
        let project = Project::load(&dir);
        let mut out = if args.compare.unwrap_or(false) {
            let line = match self.line_for(&path, args.line, args.name.as_deref()) {
                Ok(l) => l,
                Err(e) => return Ok(error_result(e)),
            };
            let runs = args.runs.unwrap_or_default();
            if runs.len() > 2 {
                return Ok(error_result("pass at most two run ids"));
            }
            let mut it = runs.into_iter();
            match insight::history_compare(&dir, &path, &self.root, line, (it.next(), it.next())) {
                Ok(v) => v,
                Err(e) => return Ok(error_result(e)),
            }
        } else {
            insight::history_list(
                &dir,
                &path,
                &self.root,
                args.limit.unwrap_or(10).clamp(1, 100),
            )
        };
        project::redact(&mut out, &project.sensitive_values());
        Ok(text_result(out))
    }

    #[tool(
        description = "How data moves. With `file`: each request's variables read and captured, hooks (reads, sets, runs, cookies), edges between requests, outside inputs with where each is defined, and files hooks call. Without: every variable with who defines, captures and reads it (`variable` narrows to one), and those never set. Sends nothing.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn hurl_graph(
        &self,
        Parameters(args): Parameters<GraphArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let mut out = if let Some(file) = &args.file {
            let path = match self.resolve(file) {
                Ok(p) => p,
                Err(e) => return Ok(error_result(e)),
            };
            let project = Project::load(&project::project_of(&path, &self.root));
            insight::file_graph(&project, &path, &self.root, args.profile.as_deref())
        } else {
            let dirs = match &args.project {
                Some(p) => match self.resolve(p) {
                    Ok(d) => vec![d],
                    Err(e) => return Ok(error_result(e)),
                },
                None => project::find_projects(&self.root),
            };
            let graphs: Vec<Value> = dirs
                .iter()
                .map(|d| {
                    let project = Project::load(d);
                    let files = project::hurl_files(d);
                    insight::project_graph(
                        &project,
                        &files,
                        &self.root,
                        args.profile.as_deref(),
                        args.variable.as_deref(),
                    )
                })
                .collect();
            json!({"projects": graphs})
        };
        let secrets = project::find_projects(&self.root)
            .iter()
            .flat_map(|d| Project::load(d).sensitive_values())
            .collect::<Vec<_>>();
        project::redact(&mut out, &secrets);
        Ok(text_result(out))
    }

    #[tool(
        description = "Hurl's language reference for this server's Hurl version: queries, predicates, filters, [Options], functions, sections, multiline bodies, each with syntax, doc and example. `name` for one keyword, `kind` for one kind, nothing for the index. Use before writing an assert, capture or option you are unsure of.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn hurl_reference(
        &self,
        Parameters(args): Parameters<ReferenceArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        match crate::reference::lookup(args.kind.as_deref(), args.name.as_deref()) {
            Ok(v) => Ok(text_result(v)),
            Err(e) => Ok(error_result(e)),
        }
    }

    #[tool(
        description = "The API operation behind a request, from the project's synced OpenAPI description: operation id, summary, parameters, security, request and response JSON schemas. Pass `file` with `line` or `name`, or `method` and `url`. Sends nothing.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn hurl_schema(
        &self,
        Parameters(args): Parameters<SchemaArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let (dir, method, url) = if let Some(file) = &args.file {
            let path = match self.resolve(file) {
                Ok(p) => p,
                Err(e) => return Ok(error_result(e)),
            };
            let line = match self.line_for(&path, args.line, args.name.as_deref()) {
                Ok(Some(l)) => l as usize,
                Ok(None) => return Ok(error_result("pass `line` or `name` for the request")),
                Err(e) => return Ok(error_result(e)),
            };
            let text = std::fs::read_to_string(&path).unwrap_or_default();
            let entries = hurl_runner::dataflow::parse_entries(&text);
            // The request containing the line, or the one a comment block above belongs to.
            let containing = entries
                .iter()
                .find(|e| e.line < line && line <= e.end_line + 1);
            let below = entries.iter().find(|e| e.line + 1 >= line);
            let Some(e) = containing.or(below).or(entries.last()) else {
                return Ok(error_result("no request in this file"));
            };
            (
                project::project_of(&path, &self.root),
                e.method.clone(),
                e.url.clone(),
            )
        } else {
            let (Some(m), Some(u)) = (&args.method, &args.url) else {
                return Ok(error_result(
                    "pass `file` with `line` or `name`, or `method` and `url`",
                ));
            };
            let dir = match &args.project {
                Some(p) => match self.resolve(p) {
                    Ok(d) => d,
                    Err(e) => return Ok(error_result(e)),
                },
                None => match project::find_projects(&self.root).into_iter().next() {
                    Some(d) => d,
                    None => return Ok(error_result("no project with a .hurl folder here")),
                },
            };
            (dir, m.to_uppercase(), u.clone())
        };
        let mut out = insight::schema_for(&dir, &method, &url);
        out["request"] = json!(format!("{method} {url}"));
        Ok(text_result(out))
    }

    #[tool(
        description = "Plan an OpenAPI sync with the sources in .hurl/settings.json: generated request files and schemas to create, update or remove, and conflicts with edited requests (never overwritten). `apply: true` asks the person, then writes. Sources that run commands need the person's approval first.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            idempotent_hint = true,
            open_world_hint = true
        )
    )]
    async fn hurl_sync(
        &self,
        Parameters(args): Parameters<SyncArgs>,
        RequestState(state): RequestState,
        InputResponses(responses): InputResponses,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let dir = match &args.project {
            Some(p) => match self.resolve(p) {
                Ok(d) => d,
                Err(e) => return Ok(error_result(e).into()),
            },
            None => match project::find_projects(&self.root).into_iter().next() {
                Some(d) => d,
                None => return Ok(error_result("no project with a .hurl folder here").into()),
            },
        };
        let project = Project::load(&dir);
        let audit_to = audit::targets(&dir, &project.mcp_settings(None));
        let audit = |outcome: &str, extra: Value| {
            let mut entry = json!({
                "client": client_name(&ctx),
                "tool": "hurl_sync",
                "project": display_path(&dir, &self.root),
                "outcome": outcome,
            });
            if let (Some(o), Value::Object(x)) = (entry.as_object_mut(), extra) {
                o.extend(x);
            }
            audit::record(&audit_to, entry);
        };
        // A source can be a shell command from the settings: it runs only once the
        // person approves, even for the plan.
        let commands: Vec<String> = project.settings["sync"]["sources"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(|s| s["command"].as_str().map(str::to_string))
            .collect();
        let apply = args.apply.unwrap_or(false);
        let mut approved_up_front = false;
        if !commands.is_empty() {
            if !ctx
                .client_capabilities()
                .is_some_and(|c| c.elicitation.is_some())
            {
                audit(
                    "refused",
                    json!({"reason": "command sources need approval", "commands": commands}),
                );
                return Ok(error_result("Not run: this project's API sync runs commands from .hurl/settings.json, which needs the person's approval, but this client can't ask for it (no MCP elicitation). The person can run `hurl-tools sync` or Hurl: Sync in the editor.").into());
            }
            let message = format!(
                "{} wants to run the API sync of {}, which runs {}:\n{}\n{}",
                client_name(&ctx),
                display_path(&dir, &self.root),
                if commands.len() == 1 {
                    "this command"
                } else {
                    "these commands"
                },
                commands
                    .iter()
                    .map(|c| format!("• {c}"))
                    .collect::<Vec<_>>()
                    .join("\n"),
                if apply {
                    "and then writes the generated requests and schemas. Go ahead?"
                } else {
                    "to plan the changes (nothing is written). Go ahead?"
                }
            );
            let fingerprint = format!("{commands:?}{apply}")
                .bytes()
                .fold(0xcbf29ce484222325u64, |h, b| {
                    (h ^ b as u64).wrapping_mul(0x100000001b3)
                });
            match self
                .consent(
                    &ctx,
                    fingerprint,
                    &message,
                    state.clone(),
                    responses.clone(),
                )
                .await
            {
                Consent::Approved => approved_up_front = true,
                Consent::Declined => {
                    audit("declined", json!({"commands": commands}));
                    return Ok(error_result(
                        "Not run: the person did not approve the sync's commands.",
                    )
                    .into());
                }
                Consent::Respond(r) => return Ok(*r),
            }
        }
        let policy = Arc::new(Policy::load(&project, None));
        let plan = self.sync_cmd(&dir, &policy, &["--dry-run", "--json"]).await;
        let Ok((_, stdout, stderr)) = plan else {
            return Ok(error_result(plan.err().unwrap_or_default()).into());
        };
        let doc: Value = serde_json::from_str(&stdout).unwrap_or(Value::Null);
        let has_sources = Project::load(&dir).settings["sync"]["sources"]
            .as_array()
            .is_some_and(|a| !a.is_empty());
        if doc.is_null() && !has_sources {
            return Ok(text_result(json!({"plan": null, "note": "No API description is set up for sync. The person can add one with `hurl-tools sync --from <openapi file or URL> --save` or the editor's **Hurl: Sync from OpenAPI**."})).into());
        }
        if doc.is_null() {
            return Ok(error_result(format!(
                "sync gave no plan: {}",
                runs::cut(&format!("{stdout}{stderr}"), 2000).0
            ))
            .into());
        }
        let changes: Vec<Value> = doc["changes"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|c| c["action"] != json!("unchanged") && c["action"] != json!("edited"))
            .map(|c| json!({"path": c["path"], "action": c["action"], "operation": c["operation"]}))
            .collect();
        let summary = json!({
            "project": display_path(&dir, &self.root),
            "sources": doc["sources"].as_array().map(|a| a.iter().map(|s| s["name"].clone()).collect::<Vec<_>>()),
            "changes": changes,
            "errors": doc["errors"],
            "warnings": doc["warnings"],
        });
        if doc["sources"].as_array().is_none_or(|a| a.is_empty()) && changes.is_empty() {
            return Ok(text_result(json!({"plan": summary, "note": "No API description is set up for sync. The person can add one with `hurl-tools sync --from <openapi file or URL> --save` or the editor's **Hurl: Sync from OpenAPI**."})).into());
        }
        if !apply || changes.is_empty() {
            return Ok(text_result(json!({"plan": summary, "applied": false})).into());
        }
        if !approved_up_front
            && !ctx
                .client_capabilities()
                .is_some_and(|c| c.elicitation.is_some())
        {
            return Ok(error_result("Not applied: a sync writes files and needs the person's approval, but this client can't ask for it (no MCP elicitation). The person can run `hurl-tools sync` or Hurl: Sync in the editor.").into());
        }
        let text = summary.to_string();
        let fingerprint = text.bytes().fold(0xcbf29ce484222325u64, |h, b| {
            (h ^ b as u64).wrapping_mul(0x100000001b3)
        });
        let lines: Vec<String> = changes
            .iter()
            .take(20)
            .map(|c| {
                format!(
                    "• {} {}",
                    c["action"].as_str().unwrap_or(""),
                    c["path"].as_str().unwrap_or("")
                )
            })
            .collect();
        let more = changes.len().saturating_sub(20);
        let message = format!(
            "{} wants to apply an API sync to {}:\n{}{}\nApply it?",
            ctx.client_info()
                .map(|i| i.name.clone())
                .unwrap_or_else(|| "An agent".into()),
            display_path(&dir, &self.root),
            lines.join("\n"),
            if more > 0 {
                format!("\nand {more} more")
            } else {
                String::new()
            }
        );
        if !approved_up_front {
            match self
                .consent(&ctx, fingerprint, &message, state, responses)
                .await
            {
                Consent::Approved => {}
                Consent::Declined => {
                    audit("declined", json!({"changes": changes.len()}));
                    return Ok(
                        error_result("Not applied: the person did not approve the sync.").into(),
                    );
                }
                Consent::Respond(r) => return Ok(*r),
            }
        }
        match self.sync_cmd(&dir, &policy, &[]).await {
            Ok((code, out, err)) => {
                audit(
                    "applied",
                    json!({"changes": changes.len(), "exitCode": code}),
                );
                Ok(text_result(json!({"plan": summary, "applied": code == Some(0), "exitCode": code, "output": runs::tail(&format!("{out}{err}"), 4000)})).into())
            }
            Err(e) => Ok(error_result(e).into()),
        }
    }

    #[tool(
        description = "The project's auth. `status`: the method and whether a token is cached and valid (never the token). `login`: starts sign-in and returns the URL (and device code) for the person; it finishes in the background and the token stays out of your sight. Check status afterwards.",
        annotations(
            read_only_hint = false,
            destructive_hint = false,
            open_world_hint = true
        )
    )]
    async fn hurl_auth(
        &self,
        Parameters(args): Parameters<AuthArgs>,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResult, ErrorData> {
        let dir = match &args.project {
            Some(p) => match self.resolve(p) {
                Ok(d) => d,
                Err(e) => return Ok(error_result(e)),
            },
            None => match project::find_projects(&self.root).into_iter().next() {
                Some(d) => d,
                None => return Ok(error_result("no project with a .hurl folder here")),
            },
        };
        let action = args.action.as_deref().unwrap_or("status");
        if !matches!(action, "status" | "login") {
            return Ok(error_result("action is `status` or `login`"));
        }
        let project = Project::load(&dir);
        let policy = Arc::new(Policy::load(&project, args.profile.as_deref()));
        if !policy.errors.is_empty() {
            return Ok(error_result(format!(
                "the agent settings in .hurl/settings.json have problems to fix first:\n{}",
                policy.errors.join("\n")
            )));
        }
        // Token requests go through a gate like runs do; it stays up while a sign-in
        // finishes in the background.
        let gate = match crate::gate::Gate::start(policy, false).await {
            Ok(g) => g,
            Err(e) => return Ok(error_result(format!("can't start the gate: {e}"))),
        };
        if action == "login" {
            audit::record(
                &audit::targets(&dir, &project.mcp_settings(args.profile.as_deref())),
                json!({
                    "client": client_name(&ctx),
                    "tool": "hurl_auth",
                    "project": display_path(&dir, &self.root),
                    "profile": args.profile,
                    "outcome": "login started",
                }),
            );
        }
        let mut cmd = tokio::process::Command::new(&self.exe);
        cmd.args(["auth", action, "--json", "--root"])
            .arg(&dir)
            .current_dir(&dir);
        runs::behind_gate(&mut cmd, &gate);
        if let Some(p) = &args.profile {
            cmd.args(["--profile", p]);
        }
        cmd.stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::null());
        let mut child = match cmd.spawn() {
            Ok(c) => c,
            Err(e) => return Ok(error_result(format!("could not start auth: {e}"))),
        };
        let stdout = child.stdout.take().expect("piped");
        let mut lines = tokio::io::AsyncBufReadExt::lines(tokio::io::BufReader::new(stdout));
        // The first step that needs the person, or the result.
        let first = tokio::time::timeout(Duration::from_secs(30), async {
            while let Ok(Some(line)) = lines.next_line().await {
                if let Ok(v) = serde_json::from_str::<Value>(&line) {
                    if matches!(
                        v["event"].as_str(),
                        Some("open" | "device" | "result" | "error")
                    ) {
                        return Some(v);
                    }
                }
            }
            None
        })
        .await
        .ok()
        .flatten();
        let Some(event) = first else {
            let _ = child.kill().await;
            return Ok(error_result("auth gave no answer within 30 s"));
        };
        match event["event"].as_str() {
            Some("open") | Some("device") => {
                // Let the sign-in finish in the background (it caches the token), for up to 10 minutes.
                tokio::spawn(async move {
                    let _gate = gate;
                    let _ = tokio::time::timeout(Duration::from_secs(600), async {
                        while let Ok(Some(_)) = lines.next_line().await {}
                        let _ = child.wait().await;
                    })
                    .await;
                    let _ = child.kill().await;
                });
                let mut out = json!({
                    "signIn": "waiting for the person",
                    "url": event["url"],
                    "note": "Show the person this URL to sign in (a browser may already have opened it). The token is cached for runs and never shown to you. Call hurl_auth with action status to see when sign-in is done.",
                });
                if let Some(code) = event["userCode"].as_str() {
                    out["userCode"] = json!(code);
                }
                Ok(text_result(out))
            }
            Some("result") => {
                let _ = child.wait().await;
                let mut r = event["result"].clone();
                project::redact(&mut r, &Project::load(&dir).sensitive_values());
                Ok(text_result(json!({"action": action, "auth": r})))
            }
            _ => {
                let _ = child.wait().await;
                Ok(error_result(
                    event["message"]
                        .as_str()
                        .unwrap_or("auth failed")
                        .to_string(),
                ))
            }
        }
    }

    #[tool(
        description = "The latest result of a .hurl file from the cache, sending nothing: per request status, failed asserts, captures and response. `line` or `name` for one request; `detail` and `select` as in hurl_run.",
        annotations(read_only_hint = true, open_world_hint = false)
    )]
    async fn hurl_last_result(
        &self,
        Parameters(args): Parameters<FileArgs>,
    ) -> Result<CallToolResult, ErrorData> {
        let path = match self.resolve(&args.file) {
            Ok(p) => p,
            Err(e) => return Ok(error_result(e)),
        };
        let dir = project::project_of(&path, &self.root);
        let project = Project::load(&dir);
        let policy = Policy::load(&project, None);
        let view = runs::View {
            detail: args.detail.unwrap_or_default(),
            select: args.select.clone(),
        };
        let cache = read_cache(&dir, &path);
        if cache.is_null() {
            return Ok(text_result(
                json!({"file": args.file, "result": null, "note": "No result yet: the file has not been run (or its cache was cleared)."}),
            ));
        }
        let line = match self.line_for(&path, args.line, args.name.as_deref()) {
            Ok(l) => l,
            Err(e) => return Ok(error_result(e)),
        };
        let in_range = |e: &&Value| {
            line.is_none_or(|l| {
                let start = e["line"].as_u64().unwrap_or(0) as u32;
                let end = e["end_line"].as_u64().map(|n| n as u32).unwrap_or(u32::MAX);
                start <= l && l < end.max(start + 1)
            })
        };
        let chosen: Vec<&Value> = cache["entries"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(in_range)
            .collect();
        let max_body = runs::body_share(policy.max_body_bytes, chosen.len());
        let entries: Vec<Value> = chosen
            .into_iter()
            .map(|e| {
                let mut response = e["response"].clone();
                // The cache keeps JSON bodies as JSON: show them as text, like a run does.
                if let Some(obj) = response.as_object_mut() {
                    if let Some(body) = obj.remove("body") {
                        let text = match body {
                            Value::String(s) => s,
                            other => serde_json::to_string_pretty(&other).unwrap_or_default(),
                        };
                        obj.insert("bodyText".into(), Value::String(text));
                    }
                }
                let captures: serde_json::Map<String, Value> = e["captures"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|c| {
                        let name = c["name"].as_str()?.to_string();
                        let v = if project::is_sensitive(&name) {
                            json!("***")
                        } else {
                            c["value"].clone()
                        };
                        Some((name, v))
                    })
                    .collect();
                let failed: Vec<Value> = e["asserts"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter(|a| a["success"] == json!(false))
                    .cloned()
                    .collect();
                let ok = e["success"] == json!(true);
                let mut item = json!({
                    "line": e["line"],
                    "request": e["request"],
                    "status": e["status"],
                    "success": e["success"],
                });
                if !failed.is_empty() {
                    item["failedAsserts"] = json!(failed);
                }
                if !captures.is_empty() {
                    item["captures"] = Value::Object(captures);
                }
                if !(ok && view.detail == runs::Detail::Summary) {
                    item["response"] = runs::response_view(&response, max_body, &view, !ok);
                }
                item
            })
            .collect();
        let truncated = entries.iter().any(|e| {
            e["response"]["bodyTruncated"] == json!(true)
                || e["response"]["selectTruncated"] == json!(true)
        });
        let mut entries = Value::Array(entries);
        project::redact(&mut entries, &project.sensitive_values());
        let mut out = json!({
            "file": display_path(&path, &self.root),
            "ranAt": cache["timestamp"],
            "profile": cache["profile"],
            "entries": entries,
            "note": runs::DATA_NOTE,
        });
        if truncated {
            out["hint"] = json!(runs::TRUNCATED_HINT);
        }
        Ok(text_result(out))
    }

    #[tool(
        description = "Run a .hurl file, or one request (`line` or `name`; `through: true` runs the ones before it too, for captures), with the project's settings, profile, variables, secrets, auth, cookies and hooks. Returns per request status, failed asserts, captures and response; use `select` or `detail` to get less. Only the project's hosts are reached. Requests that change data need the person's approval, run or are refused, per project policy; `dryRun` shows the plan first. Runs are kept in history.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = true
        )
    )]
    async fn hurl_run(
        &self,
        Parameters(args): Parameters<RunArgs>,
        RequestState(state): RequestState,
        InputResponses(responses): InputResponses,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let path = match self.resolve(&args.file) {
            Ok(p) => p,
            Err(e) => return Ok(error_result(e).into()),
        };
        let line = match self.line_for(&path, args.line, args.name.as_deref()) {
            Ok(l) => l,
            Err(e) => return Ok(error_result(e).into()),
        };
        let selection = Selection {
            line,
            through: args.through.unwrap_or(false),
        };
        let view = runs::View {
            detail: args.detail.unwrap_or_default(),
            select: args.select,
        };
        self.run_file(
            &path,
            selection,
            args.profile,
            args.variables.unwrap_or_default(),
            (args.dry_run.unwrap_or(false), view),
            (state, responses),
            &ctx,
        )
        .await
    }

    #[tool(
        description = "Send Hurl text without saving a file, in a project's context (settings, profile, variables, secrets, auth, cookies). Same hosts, approval rules and results as hurl_run. Good for trying a request before adding it to a file.",
        annotations(
            read_only_hint = false,
            destructive_hint = true,
            idempotent_hint = false,
            open_world_hint = true
        )
    )]
    async fn hurl_send(
        &self,
        Parameters(args): Parameters<SendArgs>,
        RequestState(state): RequestState,
        InputResponses(responses): InputResponses,
        ctx: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let dir = match &args.project {
            Some(p) => match self.resolve(p) {
                Ok(d) => d,
                Err(e) => return Ok(error_result(e).into()),
            },
            None => project::find_projects(&self.root)
                .into_iter()
                .next()
                .unwrap_or_else(|| self.root.clone()),
        };
        if !dir.is_dir() {
            return Ok(error_result(format!(
                "{} is not a folder",
                display_path(&dir, &self.root)
            ))
            .into());
        }
        let _guard = self.scratch.lock().await;
        // Inside .hurl/cache/ (never committed), so the run's cache and history stay with
        // the project and the editor doesn't list it as a test.
        let scratch_dir = dir.join(".hurl/cache/mcp");
        if let Err(e) = std::fs::create_dir_all(&scratch_dir) {
            return Ok(error_result(format!("can't create {}: {e}", scratch_dir.display())).into());
        }
        let file = scratch_dir.join("scratch.hurl");
        if let Err(e) = std::fs::write(&file, &args.text) {
            return Ok(error_result(format!("can't write {}: {e}", file.display())).into());
        }
        let view = runs::View {
            detail: args.detail.unwrap_or_default(),
            select: args.select,
        };
        self.run_file(
            &file,
            Selection::default(),
            args.profile,
            args.variables.unwrap_or_default(),
            (args.dry_run.unwrap_or(false), view),
            (state, responses),
            &ctx,
        )
        .await
    }
}

/// `template` with each `{{name}}` replaced by the value a run would use (agent variables,
/// then the winning definition), sensitive values masked. Names with no value (captures,
/// `newUuid`...) stay as written and are listed.
fn resolve_template(
    template: &str,
    known: &BTreeMap<String, Vec<project::VarSource>>,
    extra: &BTreeMap<String, String>,
) -> (String, Vec<String>) {
    let mut out = String::new();
    let mut unresolved = Vec::new();
    let mut rest = template;
    while let Some(start) = rest.find("{{") {
        out.push_str(&rest[..start]);
        let Some(end) = rest[start..].find("}}") else {
            break;
        };
        let name = rest[start + 2..start + end].trim();
        let value = extra.get(name).cloned().or_else(|| {
            known
                .get(name)
                .and_then(|v| v.last())
                .map(|v| v.value.clone())
        });
        match value {
            Some(_) if project::is_sensitive(name) => out.push_str("***"),
            Some(v) => out.push_str(&v),
            None => {
                out.push_str(&rest[start..start + end + 2]);
                unresolved.push(name.to_string());
            }
        }
        rest = &rest[start + end + 2..];
    }
    out.push_str(rest);
    (out, unresolved)
}

impl HurlMcp {
    #[allow(clippy::too_many_arguments)]
    async fn run_file(
        &self,
        path: &Path,
        selection: Selection,
        profile: Option<String>,
        variables: BTreeMap<String, String>,
        (dry_run, view): (bool, runs::View),
        (state, responses): (Option<String>, Option<BTreeMap<String, Value>>),
        ctx: &RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let dir = project::project_of(path, &self.root);
        let project = Project::load(&dir);
        if let Some(p) = &profile {
            if !project.profiles().contains(p) {
                return Ok(error_result(format!(
                    "no profile {p:?}; this project has {:?}",
                    project.profiles()
                ))
                .into());
            }
        }
        if let Some(bad) = variables.keys().find(|k| !valid_name(k)) {
            return Ok(error_result(format!("{bad:?} is not a valid variable name")).into());
        }
        let policy = Arc::new(Policy::load(&project, profile.as_deref()));
        let audit_to = audit::targets(&dir, &project.mcp_settings(profile.as_deref()));
        let is_send = path.ends_with(".hurl/cache/mcp/scratch.hurl");
        let audit = |outcome: &str, plan: Option<&Plan>, extra: Value| {
            let mut entry = json!({
                "client": client_name(ctx),
                "tool": if is_send { "hurl_send" } else { "hurl_run" },
                "project": display_path(&dir, &self.root),
                "file": if is_send { Value::Null } else { json!(display_path(path, &self.root)) },
                "profile": profile,
                "outcome": outcome,
                "requests": plan.map(|p| p.requests.iter().chain(&p.helpers).map(|r| format!("{} {} (line {})", r.method, r.url, r.line)).collect::<Vec<_>>()),
            });
            if let (Some(o), Value::Object(x)) = (entry.as_object_mut(), extra) {
                o.extend(x);
            }
            audit::record(&audit_to, entry);
        };
        if !policy.errors.is_empty() {
            audit("refused", None, json!({"reason": policy.errors}));
            return Ok(error_result(format!(
                "Not sent: the agent settings in .hurl/settings.json have problems to fix first:\n{}",
                policy.errors.join("\n")
            ))
            .into());
        }
        let plan = runs::plan(&project, path, &selection);
        if !plan.refusals.is_empty() {
            audit("refused", Some(&plan), json!({"reason": plan.refusals}));
            return Ok(error_result(plan.refusals.join("\n")).into());
        }
        let mutating = plan.mutating();
        if dry_run {
            let needs = match (mutating.is_empty(), policy.mutating) {
                (true, _) => "nothing: no request changes data",
                (false, Mutating::Allow) => {
                    "nothing: this profile allows requests that change data"
                }
                (false, Mutating::Confirm) => "the person's approval, asked when you run it",
                (false, Mutating::Deny) => {
                    "it can't run: this profile denies requests that change data"
                }
            };
            let mut plan_json = plan.to_json(&self.root);
            let known = project.variables(profile.as_deref());
            for r in plan_json["requests"].as_array_mut().into_iter().flatten() {
                let template = r["url"].as_str().unwrap_or_default().to_string();
                let (url, unresolved) = resolve_template(&template, &known, &variables);
                if let Ok(u) = url::Url::parse(&url) {
                    if let (Some(h), Some(port)) = (u.host_str(), u.port_or_known_default()) {
                        let host = crate::policy::normalize_host(h);
                        r["route"] = json!(if policy.allows_host(&host, port)
                            && !crate::policy::is_blocked_name(&host)
                        {
                            policy
                                .route_for(&host, port, u.scheme() == "https")
                                .display()
                        } else {
                            "blocked: not one of this project's hosts".to_string()
                        });
                    }
                }
                r["resolvedUrl"] = json!(url);
                if !unresolved.is_empty() {
                    r["unresolved"] = json!(unresolved);
                }
            }
            return Ok(text_result(json!({
                "dryRun": true,
                "plan": plan_json,
                "profile": profile,
                "policy": policy.summary(),
                "approvalNeeded": needs,
            }))
            .into());
        }
        let shadowed = runs::options_variables(path, variables.keys());
        let approved = if mutating.is_empty() {
            false
        } else {
            match policy.mutating {
                Mutating::Allow => true,
                Mutating::Deny => {
                    audit("denied", Some(&plan), json!({}));
                    return Ok(error_result(format!(
                        "Not sent: {} request(s) here change data ({}), and the {} denies that for agents (\"mcp\": {{\"mutating\": \"deny\"}}).",
                        mutating.len(),
                        list_requests(&mutating),
                        profile.as_deref().map(|p| format!("profile {p}")).unwrap_or("project".into())
                    ))
                    .into());
                }
                Mutating::Confirm => {
                    let fp = plan.fingerprint(&format!("{profile:?}{variables:?}"));
                    let message = approval_message(ctx, &plan, profile.as_deref(), &self.root);
                    match self.consent(ctx, fp, &message, state, responses).await {
                        Consent::Approved => true,
                        Consent::Declined => {
                            audit("declined", Some(&plan), json!({}));
                            return Ok(error_result(
                                "Not sent: the person did not approve these requests.",
                            )
                            .into());
                        }
                        Consent::Respond(r) => return Ok(*r),
                    }
                }
            }
        };
        let client = client_name(ctx);
        let planned = plan.clone();
        let spec = RunSpec {
            exe: &self.exe,
            project: &project,
            policy,
            file: path,
            selection,
            profile: profile.clone(),
            variables,
            approved,
            origin: format!("mcp:{client}"),
            view,
        };
        match runs::run(spec, &self.root).await {
            Ok(mut v) => {
                audit(
                    "sent",
                    Some(&planned),
                    json!({
                        "approvedToChangeData": approved,
                        "ok": v["ok"],
                        "statuses": v["entries"].as_array().map(|es| es.iter().map(|e| e["status"].clone()).collect::<Vec<_>>()),
                        "blockedByGate": v.get("blockedByGate").cloned(),
                        "proxyErrors": v.get("proxyErrors").cloned(),
                    }),
                );
                if !shadowed.is_empty() {
                    v["warnings"] = json!(shadowed
                        .iter()
                        .map(|(name, line)| format!("`{name}` is set by `variable:` in [Options] at line {line}, which wins over the value you passed; edit or remove that line to use yours"))
                        .collect::<Vec<_>>());
                }
                Ok(text_result(v).into())
            }
            Err(e) => {
                audit("error", Some(&planned), json!({"reason": format!("{e:#}")}));
                Ok(error_result(format!("the run could not start: {e:#}")).into())
            }
        }
    }

    /// Asks the person, through the client, to approve a run.
    async fn consent(
        &self,
        ctx: &RequestContext<RoleServer>,
        fingerprint: u64,
        message: &str,
        state: Option<String>,
        responses: Option<BTreeMap<String, Value>>,
    ) -> Consent {
        let can_ask = ctx
            .client_capabilities()
            .is_some_and(|c| c.elicitation.is_some());
        if !can_ask {
            return respond(error_result(
                "Not sent: these requests change data and need the person's approval, but this client can't ask for it (no MCP elicitation). The person can run them in the editor, or allow them for a profile with \"mcp\": {\"mutating\": \"allow\"} in .hurl/settings.json.",
            ));
        }
        let multi_round = ctx
            .protocol_version()
            .is_some_and(|v| v >= ProtocolVersion::V_2026_07_28);
        tracing::info!(target: "hurl_mcp", multi_round, "asking the person to approve a run");
        if multi_round {
            let mut pending = self.pending.lock().expect("pending approvals");
            pending.retain(|_, (_, at)| at.elapsed() < APPROVAL_TTL);
            if let Some(handle) = state {
                let Some((fp, _)) = pending.remove(&handle) else {
                    return respond(error_result(
                        "This approval expired or was already used: call the tool again.",
                    ));
                };
                if fp != fingerprint {
                    return respond(error_result(
                        "The requests changed after the person was asked: call the tool again to ask about the new ones.",
                    ));
                }
                let answer = responses.as_ref().and_then(|r| r.get("approve"));
                let accepted = answer.is_some_and(|a| {
                    a["action"] == json!("accept") && a["content"]["approve"] == json!(true)
                });
                return if accepted {
                    Consent::Approved
                } else {
                    Consent::Declined
                };
            }
            let handle = new_handle();
            pending.insert(handle.clone(), (fingerprint, Instant::now()));
            let mut requests = InputRequests::new();
            requests.insert(
                "approve".to_string(),
                InputRequest::Elicitation(ElicitRequest::new(
                    ElicitRequestParams::FormElicitationParams {
                        meta: None,
                        message: message.to_string(),
                        requested_schema: serde_json::from_value(json!({
                            "type": "object",
                            "properties": {"approve": {"type": "boolean", "title": "Send these requests", "default": false}},
                            "required": ["approve"]
                        }))
                        .expect("approval schema"),
                    },
                )),
            );
            return respond(InputRequiredResult::new(Some(requests), Some(handle)));
        }
        match ctx.peer.elicit::<Approval>(message.to_string()).await {
            Ok(Some(a)) if a.approve => Consent::Approved,
            Ok(_) | Err(ElicitationError::UserDeclined) | Err(ElicitationError::UserCancelled) => {
                Consent::Declined
            }
            Err(e) => respond(error_result(format!(
                "Not sent: asking for approval failed: {e}"
            ))),
        }
    }

    /// A path inside the served folder that exists.
    fn resolve(&self, rel: &str) -> Result<PathBuf, String> {
        let p = self.resolve_new(rel)?;
        if !p.exists() {
            return Err(format!("{rel} does not exist"));
        }
        Ok(p)
    }

    /// A path inside the served folder (it need not exist; its folder must).
    fn resolve_new(&self, rel: &str) -> Result<PathBuf, String> {
        let joined = if Path::new(rel).is_absolute() {
            PathBuf::from(rel)
        } else {
            self.root.join(rel)
        };
        let canonical = match joined.canonicalize() {
            Ok(c) => c,
            Err(_) => {
                let parent = joined.parent().ok_or("bad path")?;
                let name = joined.file_name().ok_or("bad path")?;
                parent
                    .canonicalize()
                    .map_err(|_| format!("{rel}: no such folder"))?
                    .join(name)
            }
        };
        if !canonical.starts_with(&self.root) {
            return Err(format!("{rel} is outside the folder this server serves"));
        }
        Ok(canonical)
    }

    /// The line of the request named `name`, or `line`.
    /// Runs `hurl-tools sync` for a project: (exit code, stdout and stderr).
    /// Downloads go through a gate, so they reach only the project's hosts.
    async fn sync_cmd(
        &self,
        dir: &Path,
        policy: &Arc<Policy>,
        extra: &[&str],
    ) -> Result<(Option<i32>, String, String), String> {
        let gate = crate::gate::Gate::start(policy.clone(), false)
            .await
            .map_err(|e| format!("can't start the gate: {e}"))?;
        let mut cmd = tokio::process::Command::new(&self.exe);
        cmd.arg("sync")
            .args(extra)
            .arg("--root")
            .arg(dir)
            .current_dir(dir)
            .stdin(std::process::Stdio::null())
            .kill_on_drop(true);
        runs::behind_gate(&mut cmd, &gate);
        let out = cmd.output();
        let out = tokio::time::timeout(Duration::from_secs(120), out)
            .await
            .map_err(|_| "the sync took longer than 120 s".to_string())?
            .map_err(|e| e.to_string())?;
        Ok((
            out.status.code(),
            String::from_utf8_lossy(&out.stdout).to_string(),
            String::from_utf8_lossy(&out.stderr).to_string(),
        ))
    }

    fn line_for(
        &self,
        path: &Path,
        line: Option<u32>,
        name: Option<&str>,
    ) -> Result<Option<u32>, String> {
        let Some(name) = name else {
            return Ok(line);
        };
        let content = std::fs::read_to_string(path).map_err(|e| e.to_string())?;
        let entries = hurl_runner::hooks::entry_hooks(&content, &Default::default())
            .ok_or("the file does not parse")?;
        entries
            .iter()
            .find(|e| e.name.as_deref() == Some(name))
            .map(|e| Some(e.line))
            .ok_or_else(|| format!("no request named {name:?} in this file"))
    }
}

#[tool_handler(router = self.tool_router)]
impl ServerHandler for HurlMcp {
    /// The same list for the server's whole life, in name order: clients may cache it
    /// (and keep it in a prompt cache) for an hour.
    async fn list_tools(
        &self,
        request: Option<PaginatedRequestParams>,
        context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        rmcp::handler::server::common::reject_cursor(request.as_ref())?;
        let hints = context
            .protocol_version()
            .is_some_and(|v| v >= ProtocolVersion::V_2026_07_28);
        Ok(ListToolsResult {
            result_type: Some(ResultType::COMPLETE),
            tools: self.tool_router.list_all(),
            meta: None,
            next_cursor: None,
            ttl_ms: hints.then_some(60 * 60 * 1000),
            cache_scope: hints.then_some(CacheScope::Private),
        })
    }

    fn get_info(&self) -> ServerConfig {
        let mut info = ServerConfig::new(ServerCapabilities::builder().enable_tools().build());
        info.server_info = Implementation::new("hurl-tools", env!("CARGO_PKG_VERSION"));
        info.instructions = Some(INSTRUCTIONS.into());
        info
    }
}

const INSTRUCTIONS: &str = "Hurl Tools: run and inspect the Hurl HTTP requests of this project (.hurl files, settings and profiles in .hurl/). Start with hurl_project, then hurl_list_requests. Check new or edited requests with hurl_check before running them; hurl_schema gives the API's schema for a request, hurl_reference gives Hurl syntax (asserts, filters, options), hurl_graph shows where values come from, hurl_history what changed between runs. Results are compact JSON: pass `select` (a JSONPath) or `detail: \"summary\"` to hurl_run and hurl_last_result to read less, and `filter` or `status` to hurl_list_requests. hurl_run and hurl_send reach only the project's own hosts; requests that change data need the person's approval or are refused, depending on the project's policy. Edit .hurl files with your own file tools.";

/// The cache document of a .hurl file, or null.
fn read_cache(project: &Path, file: &Path) -> Value {
    let rel = file
        .canonicalize()
        .ok()
        .and_then(|f| {
            project
                .canonicalize()
                .ok()
                .and_then(|p| f.strip_prefix(&p).ok().map(Path::to_path_buf))
        })
        .unwrap_or_else(|| PathBuf::from(file.file_name().unwrap_or_default()));
    let mut name = rel.into_os_string();
    name.push(".json");
    let path = project.join(".hurl/cache").join(name);
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or(Value::Null)
}

fn client_name(ctx: &RequestContext<RoleServer>) -> String {
    ctx.client_info()
        .map(|i| i.name)
        .unwrap_or_else(|| "agent".into())
}

fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars
        .next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '.')
}

fn list_requests(reqs: &[&runs::PlannedRequest]) -> String {
    reqs.iter()
        .map(|r| format!("{} {} (line {})", r.method, r.url, r.line))
        .collect::<Vec<_>>()
        .join(", ")
}

fn approval_message(
    ctx: &RequestContext<RoleServer>,
    plan: &Plan,
    profile: Option<&str>,
    root: &Path,
) -> String {
    let who = ctx
        .client_info()
        .map(|i| i.title.unwrap_or(i.name))
        .unwrap_or_else(|| "An agent".into());
    let mut lines = vec![format!(
        "{who} wants to send requests that can change data{}:",
        profile
            .map(|p| format!(" with profile {p}"))
            .unwrap_or_default()
    )];
    for r in plan.mutating() {
        lines.push(format!(
            "• {} {}  ({}, line {}{})",
            r.method,
            r.url,
            display_path(&r.file, root),
            r.line,
            r.name
                .as_deref()
                .map(|n| format!(", {n}"))
                .unwrap_or_default()
        ));
    }
    let others = plan.requests.len() + plan.helpers.len() - plan.mutating().len();
    if others > 0 {
        lines.push(format!("and {others} request(s) that only read."));
    }
    lines.push("Send them?".into());
    lines.join("\n")
}

fn new_handle() -> String {
    let mut bytes = [0u8; 16];
    let _ = getrandom::fill(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
