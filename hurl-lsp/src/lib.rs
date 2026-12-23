//! Hurl Language Server
//!
//! A professional-grade LSP for Hurl files providing:
//! - Completions (methods, sections, status codes, variables, headers, predicates, filters)
//! - Snippets (common request patterns, captures, asserts)
//! - Hover (variables, HTTP status codes, queries, predicates)
//! - Diagnostics (syntax errors via hurl_core parser)
//! - Go to Definition (variables to .env, hurl.config, or [Captures])
//! - Find References (from .env to .hurl files)
//! - Document Symbols (outline of HTTP requests)
//! - Formatting (in-process via the hurlfmt crate)
//!
//! # Performance
//!
//! Optimized with jemalloc, lazy statics, and memchr SIMD search.

mod body_format;
mod code_lens;
mod completion;
mod context;
mod diagnostics;
mod formatting;
mod hover;
pub mod hurl_spec;
mod navigation;
mod outline;
mod payloads;
pub mod query_params;
mod quick_fixes;
mod responses;
mod schemas;
mod script_hooks;
mod semantic;
pub mod settings_file;
pub mod spec;
mod text;
mod variables;
mod vocabulary;

pub use diagnostics::diagnose;

use crate::outline::{document_symbols, folding_ranges};
use crate::quick_fixes::quick_fixes;
use crate::schemas::SchemaCache;
use crate::variables::{captured_names, defines_variables, root_key, VariableInfo};
use dashmap::DashMap;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use tower_lsp::jsonrpc::Result;
use tower_lsp::lsp_types::*;
use tower_lsp::{Client, LanguageServer, LspService, Server};

/// Language server progress, at `debug` (set `HURL_TOOLS_LOG=hurl_lsp=debug`).
fn log(msg: &str) {
    tracing::debug!(target: "hurl_lsp", "{msg}");
}

#[derive(Debug)]
struct HurlLanguageServer {
    client: Client,
    /// Variables indexed by workspace root, then by variable name
    variables: DashMap<String, HashMap<String, VariableInfo>>,
    documents: DashMap<String, String>,
    /// Profiles indexed by workspace root
    profiles: DashMap<String, Vec<String>>,
    /// The profile each project runs with, by project root, as the client selects it
    /// (`activeProfiles` initialization option, `hurl/activeProfile` notification).
    /// A project without one runs without a profile.
    active_profiles: DashMap<String, String>,
    /// JSON schemas indexed by workspace root
    schemas: DashMap<String, SchemaCache>,
    /// Whether to report failed asserts from `.hurl/cache/` as diagnostics. Clients that
    /// report run results themselves (the VS Code extension) turn it off with the
    /// `runDiagnostics: false` initialization option, so a failure shows once.
    cache_diagnostics: std::sync::atomic::AtomicBool,
}

impl HurlLanguageServer {
    fn new(client: Client) -> Self {
        Self {
            client,
            variables: DashMap::new(),
            documents: DashMap::new(),
            profiles: DashMap::new(),
            active_profiles: DashMap::new(),
            schemas: DashMap::new(),
            cache_diagnostics: std::sync::atomic::AtomicBool::new(true),
        }
    }

    fn get_workspace_root(&self, uri: &Url) -> Option<PathBuf> {
        uri.to_file_path().ok().and_then(|p| {
            p.parent().map(|parent| {
                let mut current = parent.to_path_buf();
                loop {
                    let in_hurl = current.components().any(|c| c.as_os_str() == ".hurl");
                    if !in_hurl && (current.join(".hurl").is_dir() || current.join(".git").exists())
                    {
                        return current;
                    }
                    if !current.pop() {
                        break;
                    }
                }
                parent.to_path_buf()
            })
        })
    }

    /// Where Hurl resolves `file,` paths of the document at `uri`: `files.root` from
    /// .hurl/settings.json, else the document's folder.
    fn file_root_for(&self, uri: &Url) -> Option<PathBuf> {
        let root = self.get_workspace_root(uri)?;
        let path = uri.to_file_path().ok()?;
        Some(payloads::file_root(&root, &path))
    }
}

#[tower_lsp::async_trait]
impl LanguageServer for HurlLanguageServer {
    async fn initialize(&self, params: InitializeParams) -> Result<InitializeResult> {
        log("LSP initialize called");
        if let Some(false) = params
            .initialization_options
            .as_ref()
            .and_then(|o| o.get("runDiagnostics"))
            .and_then(|v| v.as_bool())
        {
            self.cache_diagnostics
                .store(false, std::sync::atomic::Ordering::Relaxed);
        }
        let client_code_actions = params
            .initialization_options
            .as_ref()
            .and_then(|o| o.get("clientCodeActions"))
            .and_then(|v| v.as_bool())
            .unwrap_or(false);
        if let Some(active) = params
            .initialization_options
            .as_ref()
            .and_then(|o| o.get("activeProfiles"))
            .and_then(|v| v.as_object())
        {
            for (root, profile) in active {
                if let Some(p) = profile.as_str().filter(|p| !p.is_empty()) {
                    self.active_profiles
                        .insert(root_key(Path::new(root)), p.to_string());
                }
            }
        }

        if let Some(folders) = params.workspace_folders {
            for folder in folders {
                if let Ok(path) = folder.uri.to_file_path() {
                    self.refresh_variables(&path).await;
                }
            }
        } else if let Some(root_uri) = params.root_uri {
            if let Ok(path) = root_uri.to_file_path() {
                self.refresh_variables(&path).await;
            }
        }

        Ok(InitializeResult {
            capabilities: ServerCapabilities {
                text_document_sync: Some(TextDocumentSyncCapability::Options(
                    TextDocumentSyncOptions {
                        open_close: Some(true),
                        change: Some(TextDocumentSyncKind::FULL),
                        save: Some(TextDocumentSyncSaveOptions::SaveOptions(SaveOptions {
                            include_text: Some(true),
                        })),
                        ..Default::default()
                    },
                )),
                completion_provider: Some(CompletionOptions {
                    trigger_characters: Some(vec![
                        // Symbols
                        "{".to_string(),
                        "[".to_string(),
                        "<".to_string(),
                        ":".to_string(),
                        " ".to_string(),
                        "\"".to_string(),
                        "/".to_string(),
                        ".".to_string(),
                        "@".to_string(),
                        // Letters - trigger on any letter for responsive completion
                        "a".to_string(),
                        "b".to_string(),
                        "c".to_string(),
                        "d".to_string(),
                        "e".to_string(),
                        "f".to_string(),
                        "g".to_string(),
                        "h".to_string(),
                        "i".to_string(),
                        "j".to_string(),
                        "k".to_string(),
                        "l".to_string(),
                        "m".to_string(),
                        "n".to_string(),
                        "o".to_string(),
                        "p".to_string(),
                        "q".to_string(),
                        "r".to_string(),
                        "s".to_string(),
                        "t".to_string(),
                        "u".to_string(),
                        "v".to_string(),
                        "w".to_string(),
                        "x".to_string(),
                        "y".to_string(),
                        "z".to_string(),
                        "A".to_string(),
                        "B".to_string(),
                        "C".to_string(),
                        "D".to_string(),
                        "E".to_string(),
                        "F".to_string(),
                        "G".to_string(),
                        "H".to_string(),
                        "I".to_string(),
                        "J".to_string(),
                        "K".to_string(),
                        "L".to_string(),
                        "M".to_string(),
                        "N".to_string(),
                        "O".to_string(),
                        "P".to_string(),
                        "Q".to_string(),
                        "R".to_string(),
                        "S".to_string(),
                        "T".to_string(),
                        "U".to_string(),
                        "V".to_string(),
                        "W".to_string(),
                        "X".to_string(),
                        "Y".to_string(),
                        "Z".to_string(),
                        // Numbers (for status codes)
                        "0".to_string(),
                        "1".to_string(),
                        "2".to_string(),
                        "3".to_string(),
                        "4".to_string(),
                        "5".to_string(),
                        "6".to_string(),
                        "7".to_string(),
                        "8".to_string(),
                        "9".to_string(),
                    ]),
                    resolve_provider: Some(false),
                    ..Default::default()
                }),
                hover_provider: Some(HoverProviderCapability::Simple(true)),
                semantic_tokens_provider: Some(
                    SemanticTokensServerCapabilities::SemanticTokensOptions(
                        SemanticTokensOptions {
                            legend: semantic::legend(),
                            full: Some(SemanticTokensFullOptions::Bool(true)),
                            range: Some(false),
                            ..Default::default()
                        },
                    ),
                ),
                definition_provider: Some(OneOf::Left(true)),
                references_provider: Some(OneOf::Left(true)),
                document_symbol_provider: Some(OneOf::Left(true)),
                document_formatting_provider: Some(OneOf::Left(true)),
                // Editors without their own (the VS Code extension has richer ones and
                // says so with `clientCodeActions`) get folding and quick fixes here.
                folding_range_provider: (!client_code_actions)
                    .then_some(FoldingRangeProviderCapability::Simple(true)),
                code_action_provider: (!client_code_actions).then(|| {
                    CodeActionProviderCapability::Options(CodeActionOptions {
                        code_action_kinds: Some(vec![CodeActionKind::QUICKFIX]),
                        ..Default::default()
                    })
                }),
                code_lens_provider: Some(CodeLensOptions {
                    resolve_provider: Some(false),
                }),
                ..Default::default()
            },
            ..Default::default()
        })
    }

    async fn initialized(&self, _: InitializedParams) {
        log("initialized notification received");

        // Register file watcher for schema files
        let registration = Registration {
            id: "schema-watcher".to_string(),
            method: "workspace/didChangeWatchedFiles".to_string(),
            register_options: Some(
                serde_json::to_value(DidChangeWatchedFilesRegistrationOptions {
                    watchers: vec![
                        FileSystemWatcher {
                            glob_pattern: GlobPattern::String("**/*.schema.json".to_string()),
                            kind: Some(WatchKind::all()),
                        },
                        FileSystemWatcher {
                            glob_pattern: GlobPattern::String("**/schemas.json".to_string()),
                            kind: Some(WatchKind::all()),
                        },
                        // Folders too: of a new folder with files in it (a pull, a checkout),
                        // editors may only report the folder.
                        FileSystemWatcher {
                            glob_pattern: GlobPattern::String("**/.hurl/schemas/**".to_string()),
                            kind: Some(WatchKind::all()),
                        },
                    ],
                })
                .unwrap(),
            ),
        };
        if let Err(e) = self.client.register_capability(vec![registration]).await {
            log(&format!("Failed to register schema file watcher: {}", e));
        }
        // Schemas read before the client was watching may be out of date (an API sync right
        // after startup writes them), and no event will say so: read them again.
        self.schemas.clear();

        self.client
            .log_message(MessageType::INFO, "Hurl LSP initialized")
            .await;
        log("initialized complete");
    }

    async fn shutdown(&self) -> Result<()> {
        Ok(())
    }

    async fn did_open(&self, params: DidOpenTextDocumentParams) {
        log(&format!("did_open: {}", params.text_document.uri));
        let uri = params.text_document.uri.clone();
        let content = params.text_document.text.clone();
        self.documents.insert(uri.to_string(), content.clone());

        log("did_open: getting workspace root");
        if let Some(root) = self.get_workspace_root(&uri) {
            log(&format!("did_open: refreshing variables from {:?}", root));
            self.refresh_variables(&root).await;
        }

        log("did_open: publishing diagnostics");
        self.publish_diagnostics(&uri, &content).await;
        log("did_open: complete");
    }

    async fn did_change(&self, params: DidChangeTextDocumentParams) {
        let uri = params.text_document.uri.clone();
        if let Some(change) = params.content_changes.into_iter().last() {
            let content = change.text.clone();
            self.documents.insert(uri.to_string(), content.clone());
            self.publish_diagnostics(&uri, &content).await;
        }
    }

    async fn did_save(&self, params: DidSaveTextDocumentParams) {
        let uri = params.text_document.uri;
        let path = uri.path();

        if defines_variables(path) {
            if let Some(root) = self.get_workspace_root(&uri) {
                self.variables_changed(&root).await;
            }
        }

        // Reload schemas when a schema file is saved
        if path.ends_with(".schema.json") || path.ends_with("schemas.json") {
            self.reload_schemas(path).await;
        }

        // Clone before awaiting: a map guard held across `.await` blocks every handler that
        // writes the same shard (didOpen/didChange), and tower-lsp polls all handlers on one
        // task, so the server would hang. Saving many files at once (an API sync) did that.
        let content = self.documents.get(&uri.to_string()).map(|c| c.clone());
        if let Some(content) = content {
            self.publish_diagnostics(&uri, &content).await;
        }
    }

    async fn did_change_watched_files(&self, params: DidChangeWatchedFilesParams) {
        let mut schemas = false;
        let mut levels: Vec<PathBuf> = Vec::new();
        for event in &params.changes {
            let path = event.uri.path();
            if path.ends_with(".schema.json")
                || path.ends_with("schemas.json")
                || path.contains("/.hurl/schemas/")
            {
                if !schemas {
                    self.reload_schemas(path).await;
                    schemas = true; // One reload is enough
                }
            } else if defines_variables(path) {
                // A .env, settings.json or .hurl file changed on disk (an edit, a script's
                // vars.persist, a git pull): its variables feed hovers and checks.
                if let Some(root) = self.get_workspace_root(&event.uri) {
                    if !levels.contains(&root) {
                        levels.push(root);
                    }
                }
            }
        }
        for level in levels {
            self.variables_changed(&level).await;
        }
    }

    async fn did_close(&self, params: DidCloseTextDocumentParams) {
        let uri = params.text_document.uri.to_string();
        self.documents.remove(&uri);
    }

    async fn hover(&self, params: HoverParams) -> Result<Option<Hover>> {
        self.hover_at(params).await
    }

    async fn goto_definition(
        &self,
        params: GotoDefinitionParams,
    ) -> Result<Option<GotoDefinitionResponse>> {
        self.definition_at(params).await
    }

    async fn references(&self, params: ReferenceParams) -> Result<Option<Vec<Location>>> {
        self.references_at(params).await
    }

    async fn semantic_tokens_full(
        &self,
        params: SemanticTokensParams,
    ) -> Result<Option<SemanticTokensResult>> {
        if settings_file::is_settings(params.text_document.uri.path()) {
            return Ok(None);
        }
        let uri = params.text_document.uri.to_string();
        let Some(content) = self.documents.get(&uri).map(|c| c.clone()) else {
            return Ok(None);
        };
        Ok(Some(SemanticTokensResult::Tokens(SemanticTokens {
            result_id: None,
            data: semantic::encode(&semantic::tokens(&content)),
        })))
    }

    async fn document_symbol(
        &self,
        params: DocumentSymbolParams,
    ) -> Result<Option<DocumentSymbolResponse>> {
        let uri = &params.text_document.uri;

        if !uri.path().ends_with(".hurl") {
            return Ok(None);
        }

        let uri_str = uri.to_string();
        let content = match self.documents.get(&uri_str) {
            Some(c) => c.clone(),
            None => return Ok(None),
        };

        let symbols = document_symbols(&content);
        Ok(Some(DocumentSymbolResponse::Nested(symbols)))
    }

    async fn folding_range(&self, params: FoldingRangeParams) -> Result<Option<Vec<FoldingRange>>> {
        if settings_file::is_settings(params.text_document.uri.path()) {
            return Ok(None);
        }
        let uri = params.text_document.uri.to_string();
        let Some(content) = self.documents.get(&uri).map(|c| c.clone()) else {
            return Ok(None);
        };
        Ok(Some(folding_ranges(&content)))
    }

    async fn code_action(&self, params: CodeActionParams) -> Result<Option<CodeActionResponse>> {
        let uri = params.text_document.uri.clone();
        if settings_file::is_settings(uri.path()) {
            let fixes = settings_file::fixes(&uri, &params.context.diagnostics);
            return Ok((!fixes.is_empty()).then_some(fixes));
        }
        let Some(content) = self.documents.get(&uri.to_string()).map(|c| c.clone()) else {
            return Ok(None);
        };
        let vars = self.get_variables(&uri).await;
        let mut known: Vec<String> = vars.keys().cloned().collect();
        known.extend(captured_names(&content));
        let lines: Vec<&str> = content.lines().collect();
        let actions = quick_fixes(&uri, &lines, &params.context.diagnostics, &known);
        Ok((!actions.is_empty()).then_some(actions))
    }

    async fn formatting(&self, params: DocumentFormattingParams) -> Result<Option<Vec<TextEdit>>> {
        let uri = &params.text_document.uri;

        if !uri.path().ends_with(".hurl") {
            return Ok(None);
        }

        let uri_str = uri.to_string();
        let content = match self.documents.get(&uri_str) {
            Some(c) => c.clone(),
            None => return Ok(None),
        };

        Ok(self.format_document(&content))
    }

    async fn code_lens(&self, params: CodeLensParams) -> Result<Option<Vec<CodeLens>>> {
        self.code_lenses(params).await
    }

    async fn completion(&self, params: CompletionParams) -> Result<Option<CompletionResponse>> {
        let started = std::time::Instant::now();
        let uri = params.text_document_position.text_document.uri.clone();
        let position = params.text_document_position.position;
        let result = self.completion_inner(params).await;
        tracing::debug!(
            target: "hurl_lsp",
            uri = %uri,
            line = position.line + 1,
            character = position.character,
            items = match &result {
                Ok(Some(CompletionResponse::Array(a))) => a.len(),
                Ok(Some(CompletionResponse::List(l))) => l.items.len(),
                _ => 0,
            },
            ms = started.elapsed().as_millis() as u64,
            "completion"
        );
        result
    }
}

/// Ends the process when the client sends `exit`. tower-lsp stops answering then, but
/// keeps reading standard input until it closes, and editors that keep it open (Neovim's
/// `:lsp restart`, `vim.lsp.stop_client`) saw a server that never went away. Exits 0 after
/// `shutdown`, 1 without it, as the protocol says.
struct ExitOnExit<S> {
    inner: S,
    shut_down: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl<S> tower::Service<tower_lsp::jsonrpc::Request> for ExitOnExit<S>
where
    S: tower::Service<tower_lsp::jsonrpc::Request>,
{
    type Response = S::Response;
    type Error = S::Error;
    type Future = S::Future;

    fn poll_ready(
        &mut self,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::result::Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }

    fn call(&mut self, req: tower_lsp::jsonrpc::Request) -> Self::Future {
        use std::sync::atomic::Ordering;
        match req.method() {
            "shutdown" => self.shut_down.store(true, Ordering::SeqCst),
            "exit" => {
                let code = if self.shut_down.load(Ordering::SeqCst) {
                    0
                } else {
                    1
                };
                log("hurl-lsp exiting (exit notification)");
                // A moment for any response still being written.
                std::thread::spawn(move || {
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    std::process::exit(code);
                });
            }
            _ => {}
        }
        self.inner.call(req)
    }
}

#[tokio::main]
pub async fn main() {
    // Set up panic hook to log panics
    std::panic::set_hook(Box::new(|panic_info| {
        // stderr shows in the editor's language server output; the log may be off.
        let msg = format!("PANIC: {}", panic_info);
        eprintln!("hurl-lsp: {msg}");
        tracing::error!(target: "hurl_lsp", "{msg}");
    }));

    log("hurl-lsp starting");

    let stdin = tokio::io::stdin();
    let stdout = tokio::io::stdout();

    let (service, socket) = LspService::build(HurlLanguageServer::new)
        .custom_method("hurl/requestSchema", HurlLanguageServer::request_schema)
        .custom_method("hurl/activeProfile", HurlLanguageServer::active_profile)
        .custom_method("hurl/variables", HurlLanguageServer::variables_request)
        .finish();
    let service = ExitOnExit {
        inner: service,
        shut_down: Default::default(),
    };
    Server::new(stdin, stdout, socket).serve(service).await;

    log("hurl-lsp exiting");
}

#[cfg(test)]
mod tests;
