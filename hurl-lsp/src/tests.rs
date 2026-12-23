use super::*;
use crate::schemas::match_pattern_parts;
use crate::script_hooks;
use crate::variables::{root_key, VariablesParams};
use serde_json::json;
use std::fs;

#[test]
fn reads_mirrored_cache_with_responses() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join("api")).unwrap();
    std::fs::create_dir_all(root.join(".hurl/cache/api")).unwrap();
    let src = "GET http://x/users\nHTTP 200\n[Asserts]\njsonpath \"$.\n";
    std::fs::write(root.join("api/u.hurl"), src).unwrap();
    let cache = json!({"version": 2, "file": "api/u.hurl", "timestamp": "t", "success": true, "time_ms": 1,
        "entries": [{"index": 1, "line": 1, "end_line": 0, "request": "GET http://x/users", "success": true,
            "status": 200, "time_ms": 1, "asserts": [], "captures": [],
            "response": {"headers": [], "body": {"total": 3}}}]});
    std::fs::write(root.join(".hurl/cache/api/u.hurl.json"), cache.to_string()).unwrap();
    let uri = Url::from_file_path(root.join("api/u.hurl")).unwrap();
    let (service, _) = LspService::new(HurlLanguageServer::new);
    std::fs::create_dir_all(root.join(".hurl")).unwrap();
    let items = service
        .inner()
        .cached_jsonpath_completions(&uri, src, Position::new(3, 11))
        .unwrap();
    assert_eq!(items[0].label, "total");
}

/// Saves and edits of many files at once (an API sync applying its changes) must not
/// hang the server: run it over an in-memory pipe, as VS Code drives it.
#[test]
fn saving_while_other_documents_change_does_not_hang() {
    // A deadlocked runtime never fires its own timeouts: watch it from another thread.
    let (done_tx, done_rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap()
            .block_on(saves_and_edits_over_a_pipe());
        let _ = done_tx.send(());
    });
    done_rx
        .recv_timeout(std::time::Duration::from_secs(60))
        .expect("the server hung on many saves and edits at once");
}

async fn saves_and_edits_over_a_pipe() {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join(".hurl")).unwrap();
    let (client_end, server_end) = tokio::io::duplex(1 << 20);
    let (server_read, server_write) = tokio::io::split(server_end);
    let (mut client_read, mut client_write) = tokio::io::split(client_end);
    let (service, socket) = LspService::new(HurlLanguageServer::new);
    tokio::spawn(Server::new(server_read, server_write, socket).serve(service));

    // Read everything the server sends; answer its requests; note answer ids.
    let (answered_tx, mut answered_rx) = tokio::sync::mpsc::unbounded_channel::<i64>();
    let (reply_tx, mut reply_rx) = tokio::sync::mpsc::unbounded_channel::<serde_json::Value>();
    tokio::spawn(async move {
        let mut buf = Vec::new();
        let mut chunk = [0u8; 8192];
        loop {
            let n = match client_read.read(&mut chunk).await {
                Ok(0) | Err(_) => return,
                Ok(n) => n,
            };
            buf.extend_from_slice(&chunk[..n]);
            while let Some(end) = buf.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&buf[..end]).to_string();
                let len: usize = head
                    .lines()
                    .find_map(|l| l.strip_prefix("Content-Length: "))
                    .and_then(|v| v.trim().parse().ok())
                    .unwrap_or(0);
                if buf.len() < end + 4 + len {
                    break;
                }
                let msg: serde_json::Value =
                    serde_json::from_slice(&buf[end + 4..end + 4 + len]).unwrap();
                buf.drain(..end + 4 + len);
                match (msg.get("id").and_then(|v| v.as_i64()), msg.get("method")) {
                    (Some(id), Some(_)) => {
                        let _ = reply_tx.send(json!({"jsonrpc": "2.0", "id": id, "result": null}));
                    }
                    (Some(id), None) => {
                        let _ = answered_tx.send(id);
                    }
                    _ => {}
                }
            }
        }
    });
    let (out_tx, mut out_rx) = tokio::sync::mpsc::unbounded_channel::<serde_json::Value>();
    tokio::spawn(async move {
        loop {
            let msg = tokio::select! {
                Some(m) = out_rx.recv() => m,
                Some(m) = reply_rx.recv() => m,
                else => return,
            };
            let body = msg.to_string();
            let frame = format!("Content-Length: {}\r\n\r\n{body}", body.len());
            if client_write.write_all(frame.as_bytes()).await.is_err() {
                return;
            }
        }
    });
    let root = Url::from_directory_path(tmp.path()).unwrap();
    let send = |m: serde_json::Value| out_tx.send(m).unwrap();
    send(json!({"jsonrpc": "2.0", "id": 1, "method": "initialize",
        "params": {"rootUri": root, "capabilities": {}, "workspaceFolders": [{"uri": root, "name": "t"}]}}));
    send(json!({"jsonrpc": "2.0", "method": "initialized", "params": {}}));
    let uris: Vec<Url> = (0..60)
        .map(|i| Url::from_file_path(tmp.path().join(format!("gen{i}.hurl"))).unwrap())
        .collect();
    for u in &uris {
        send(json!({"jsonrpc": "2.0", "method": "textDocument/didOpen",
            "params": {"textDocument": {"uri": u, "languageId": "hurl", "version": 1, "text": ""}}}));
    }
    for u in &uris {
        send(json!({"jsonrpc": "2.0", "method": "textDocument/didChange",
            "params": {"textDocument": {"uri": u, "version": 2}, "contentChanges": [{"text": "GET {{host}}/x/{{id}}\nHTTP 200\n"}]}}));
        send(
            json!({"jsonrpc": "2.0", "method": "textDocument/didSave", "params": {"textDocument": {"uri": u}}}),
        );
    }
    send(
        json!({"jsonrpc": "2.0", "id": 99, "method": "textDocument/documentSymbol",
        "params": {"textDocument": {"uri": uris[0]}}}),
    );
    let answered = tokio::time::timeout(std::time::Duration::from_secs(20), async {
        while let Some(id) = answered_rx.recv().await {
            if id == 99 {
                return true;
            }
        }
        false
    })
    .await;
    assert_eq!(
        answered,
        Ok(true),
        "the server still answers after many saves and edits"
    );
}

#[tokio::test]
async fn projects_inherit_variables_from_the_workspace_levels_above() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join(".hurl")).unwrap();
    std::fs::write(root.join(".hurl/.env"), "token=ws\nhost=ws\n").unwrap();
    std::fs::write(
        root.join(".hurl/settings.json"),
        r#"{"variables": {"inline": {"region": "eu"}}}"#,
    )
    .unwrap();
    std::fs::create_dir_all(root.join("pets/.hurl")).unwrap();
    std::fs::write(root.join("pets/.hurl/.env"), "host=pets\n").unwrap();
    std::fs::create_dir_all(root.join("alone/.hurl")).unwrap();
    std::fs::write(
        root.join("alone/.hurl/settings.json"),
        r#"{"inherit": false}"#,
    )
    .unwrap();
    let (service, _) = LspService::new(HurlLanguageServer::new);
    let server = service.inner();
    let undefined = |diags: Vec<Diagnostic>| -> Vec<String> {
        diags
            .into_iter()
            .filter(|d| d.message.contains("not defined"))
            .map(|d| d.message)
            .collect()
    };
    let src = "GET {{host}}/x?r={{region}}\nAuthorization: {{token}}\n";
    let pets = Url::from_file_path(root.join("pets/a.hurl")).unwrap();
    assert!(undefined(server.get_diagnostics(&pets, src).await).is_empty());
    let vars = server.load_all_variables(&root.join("pets"));
    assert!(vars.contains_key("TOKEN") || vars.contains_key("token"));
    assert_eq!(
        vars["host"].effective().map(|l| l.value.as_str()),
        Some("pets"),
        "the nearest level's value wins, as in the runner"
    );
    let alone = Url::from_file_path(root.join("alone/a.hurl")).unwrap();
    assert_eq!(
        undefined(server.get_diagnostics(&alone, src).await).len(),
        3
    );
}

#[tokio::test]
async fn the_nearest_level_wins_over_settings_above_and_inactive_env_files_rank_last() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join(".hurl")).unwrap();
    std::fs::write(
        root.join(".hurl/settings.json"),
        r#"{"variables": {"inline": {"user": "thomas", "region": "eu"}}}"#,
    )
    .unwrap();
    std::fs::create_dir_all(root.join("orders/.hurl/scripts")).unwrap();
    std::fs::write(
        root.join("orders/.hurl/.env"),
        "user=thomas o'neil
",
    )
    .unwrap();
    std::fs::write(
        root.join("orders/.hurl/.env.zz-staging"),
        "user=staging
",
    )
    .unwrap();
    let (service, _) = LspService::new(HurlLanguageServer::new);
    let server = service.inner();
    let vars = server.load_all_variables(&root.join("orders"));
    let user = vars["user"].effective().unwrap();
    assert_eq!(user.value, "thomas o'neil", "as in the runner");
    assert_eq!(user.file_name, "orders/.hurl/.env", "hovers name the level");
    assert_eq!(vars["region"].effective().unwrap().value, "eu");
    assert_eq!(
        vars["user"].all_sources().last().unwrap().value,
        "staging",
        "an env file HURL_ENV does not name ranks last"
    );
    // So an inline query parameter with the nearest value gets the encoding warning.
    let uri = Url::from_file_path(root.join("orders/a.hurl")).unwrap();
    let diags = server
        .get_diagnostics(&uri, "GET http://localhost:8080/x?who={{user}}\nHTTP 200\n")
        .await;
    assert!(
        diags.iter().any(|d| d.message.contains("can't carry")),
        "{diags:?}"
    );
    assert!(
        !diags
            .iter()
            .any(|d| d.message.contains("space after the colon")),
        "a request line is not a header: {diags:?}"
    );
}

/// A name without a value is one problem, however often it is used. Outside a project it
/// is only a note: the value may come from the command line.
#[tokio::test]
async fn an_undefined_variable_is_reported_once() {
    let src = "GET {{host}}/a\nHTTP 200\n\nGET {{host}}/b?q={{key}}\nHTTP 200\n";
    for (project, severity) in [
        (true, DiagnosticSeverity::WARNING),
        (false, DiagnosticSeverity::INFORMATION),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        if project {
            std::fs::create_dir_all(tmp.path().join(".hurl")).unwrap();
        }
        let uri = Url::from_file_path(tmp.path().join("a.hurl")).unwrap();
        let (service, _) = LspService::new(HurlLanguageServer::new);
        let diags = service.inner().get_diagnostics(&uri, src).await;
        let undefined: Vec<_> = diags
            .iter()
            .filter(|d| d.message.contains("is used but not defined"))
            .map(|d| (d.range.start.line, d.severity))
            .collect();
        assert_eq!(undefined, [(0, Some(severity)), (3, Some(severity))]);
    }
}

/// A value that another file captures or sets in a script is defined: runs pass it on.
#[tokio::test]
async fn values_of_other_files_are_not_undefined() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    fs::create_dir_all(root.join(".hurl/scripts")).unwrap();
    fs::write(
        root.join(".hurl/scripts/keep.js"),
        "vars.set(\"tenant\", 1);\n",
    )
    .unwrap();
    fs::write(
        root.join("login.hurl"),
        "# @after keep.js\nGET http://a\nHTTP 200\n[Captures]\ntoken: jsonpath \"$.t\"\n",
    )
    .unwrap();
    let src = "GET http://a/{{token}}/{{tenant}}/{{nowhere}}\nHTTP 200\n";
    let path = root.join("users.hurl");
    fs::write(&path, src).unwrap();
    let (service, _socket) = LspService::new(HurlLanguageServer::new);
    let uri = Url::from_file_path(&path).unwrap();
    let diags = service.inner().get_diagnostics(&uri, src).await;
    let found: Vec<_> = diags
        .iter()
        .filter(|d| matches!(&d.code, Some(NumberOrString::String(c)) if c == "L004"))
        .map(|d| d.message.lines().next().unwrap())
        .collect();
    assert_eq!(found, ["Variable `nowhere` is used but not defined."]);
}

/// Variables as Hurl reads them: `{{ name }}` with spaces, `-` in names, and names that
/// `[Options] variable:` defines for the next requests.
#[tokio::test]
async fn variables_read_like_hurl() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join(".hurl")).unwrap();
    let uri = Url::from_file_path(root.join("a.hurl")).unwrap();
    let (service, _) = LspService::new(HurlLanguageServer::new);
    let server = service.inner();
    let src = "GET http://x/{{ missing-one }}\n[Options]\nvariable: api-key=1\nHTTP 200\n\nGET http://x/{{api-key}}?d={{ newDate }}\nHTTP 200\n[Asserts]\nbytes decode \"utf-8\" == \"x\"\n";
    let diags = server.get_diagnostics(&uri, src).await;
    let undefined: Vec<_> = diags
        .iter()
        .filter(|d| d.message.contains("is used but not defined"))
        .map(|d| d.message.lines().next().unwrap().to_string())
        .collect();
    assert_eq!(
        undefined,
        vec!["Variable `missing-one` is used but not defined.".to_string()],
        "{diags:?}"
    );
    let old = diags
        .iter()
        .find(|d| d.message.contains("older name"))
        .expect("decode flagged");
    assert_eq!(old.tags, Some(vec![DiagnosticTag::DEPRECATED]));
    assert_eq!((old.range.start.line, old.range.start.character), (8, 6));
}

#[tokio::test]
async fn captured_values_are_those_of_the_selected_profile() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path();
    let root = ws.join("api");
    std::fs::create_dir_all(ws.join(".git")).unwrap();
    for (file, text) in [
        (".hurl/.env.cache", "upper=1\n"),
        ("api/.hurl/.env.cache", "token=plain\n"),
        ("api/.hurl/.env.cache.dev", "token=dev\n"),
        ("api/.hurl/.env.cache.x%20y", "token=xy\n"),
    ] {
        let path = ws.join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let (service, _) = LspService::new(HurlLanguageServer::new);
    let server = service.inner();
    let key = root_key(&root);
    for (profile, value) in [
        (None, Some("plain")),
        (Some("dev"), Some("dev")),
        (Some("x y"), Some("xy")),
        (Some("prod"), None),
    ] {
        match profile {
            Some(p) => server.active_profiles.insert(key.clone(), p.to_string()),
            None => server.active_profiles.remove(&key).map(|(_, p)| p),
        };
        let vars = server.load_all_variables(&root);
        let token = vars.get("token");
        assert_eq!(
            token.and_then(|v| v.effective()).map(|l| l.value.as_str()),
            value,
            "{profile:?}"
        );
        assert!(token.is_none_or(|v| v.all_sources().len() == 1));
        assert!(!vars.contains_key("upper"), "runs don't read it");
    }
}

#[test]
fn hooks_come_from_the_workspace_when_the_project_lacks_them() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join(".git")).unwrap();
    std::fs::create_dir_all(root.join(".hurl/scripts")).unwrap();
    std::fs::write(
        root.join(".hurl/scripts/stamp.js"),
        "export function before() {}\n",
    )
    .unwrap();
    std::fs::create_dir_all(root.join("orders/.hurl/scripts")).unwrap();
    let scripts = root.join("orders/.hurl/scripts");
    assert!(script_hooks::diagnostics("# @before stamp.js\nGET http://x\n", &scripts).is_empty());
    assert_eq!(script_hooks::list_scripts(&scripts), vec!["stamp.js"]);
    let missing = script_hooks::diagnostics("# @before nope.js\nGET http://x\n", &scripts);
    assert_eq!(missing.len(), 1);
}

#[tokio::test]
async fn checks_form_fields_json_blocks_and_files_against_the_project() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join(".hurl/schemas/request")).unwrap();
    std::fs::create_dir_all(root.join("api")).unwrap();
    std::fs::write(root.join("api/cat.png"), [0u8, 1]).unwrap();
    std::fs::write(
        root.join(".hurl/schemas/request/upload.schema.json"),
        json!({"x-url": "**/upload", "x-method": "POST", "x-content-type": "multipart/form-data",
            "type": "object", "required": ["title", "photo"],
            "properties": {"title": {"type": "string"}, "tags": {"enum": ["a", "b"]},
                "photo": {"type": "string", "format": "binary"}}})
        .to_string(),
    )
    .unwrap();
    std::fs::write(
        root.join(".hurl/schemas/request/users.schema.json"),
        json!({"x-url": "**/users", "type": "object", "required": ["name"],
            "properties": {"name": {"type": "string"}}})
        .to_string(),
    )
    .unwrap();
    let src = "POST http://x/upload\n[Multipart]\nphoto: file,cat.png;\n\n\nPOST http://x/users\n```json\n{\"nom\": 1}\n```\n\nPOST http://x/upload\n[Multipart]\ntitle: t\nphoto: file,dog.png;\n";
    let uri = Url::from_file_path(root.join("api/a.hurl")).unwrap();
    let (service, _) = LspService::new(HurlLanguageServer::new);
    let codes: Vec<(u32, String)> = service
        .inner()
        .get_diagnostics(&uri, src)
        .await
        .into_iter()
        .filter_map(|d| match d.code {
            // S001 is also the tab-style hint (source hurl-lsp): keep the schema ones.
            Some(NumberOrString::String(c))
                if c == "F001"
                    || (c.starts_with('S') && d.source.as_deref() == Some("hurl-schema")) =>
            {
                Some((d.range.start.line, c))
            }
            _ => None,
        })
        .collect();
    // Missing `title`; the ```json block fails the users schema; dog.png is missing
    // next to the .hurl file (cat.png, beside it, is found).
    assert_eq!(
        codes,
        vec![
            (1, "S004".to_string()),
            (6, "S001".to_string()),
            (13, "F001".to_string())
        ]
    );
    let lines: Vec<&str> = src.lines().collect();
    let mut items = service
        .inner()
        .form_field_completions(&uri, &lines, Position::new(3, 0), true);
    // Required fields sort first; `photo` is already written.
    items.sort_by(|a, b| a.sort_text.cmp(&b.sort_text));
    let labels: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
    assert_eq!(labels, vec!["title", "tags"]);
    assert_eq!(items[1].insert_text.as_deref(), Some("tags: ${1|a,b|}"));
}

#[tokio::test]
async fn request_schema_returns_the_form_schema_for_the_request_form() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join(".hurl/schemas/request")).unwrap();
    std::fs::write(
        root.join(".hurl/schemas/request/upload.schema.json"),
        json!({"x-url": "**/upload", "x-method": "POST", "x-content-type": "multipart/form-data",
            "type": "object", "required": ["photo"],
            "properties": {"title": {"type": "string"}, "photo": {"type": "string", "format": "binary"}}})
        .to_string(),
    )
    .unwrap();
    let src = "GET http://x/other\n\nPOST http://x/upload\n[Multipart]\ntitle: t\n";
    let uri = Url::from_file_path(root.join("a.hurl")).unwrap();
    let (service, _) = LspService::new(HurlLanguageServer::new);
    let v = service.inner().request_schema_for(&uri, src, 2);
    assert_eq!(v["multipart"]["name"], "upload");
    assert_eq!(v["multipart"]["required"], json!(["photo"]));
    assert_eq!(v["multipart"]["properties"]["photo"]["format"], "binary");
    assert!(v["form"].is_null());
    assert!(v["query"].is_null());
    assert!(v["json"].is_null(), "the upload schema is multipart only");
    let other = service.inner().request_schema_for(&uri, src, 0);
    assert!(other["multipart"].is_null(), "GET /other matches no schema");
}

#[test]
fn loads_schemas_written_by_sync() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let dir = root.join(".hurl/schemas/generated");
    std::fs::create_dir_all(&dir).unwrap();
    let schema = |method: &str, status: Option<&str>| {
        let mut s = json!({"$schema": "https://json-schema.org/draft/2020-12/schema", "x-url": "**/pets",
            "x-method": method, "x-content-type": "application/json", "type": "object",
            "properties": {"name": {"type": "string"}}, "required": ["name"]});
        if let Some(st) = status {
            s["x-status"] = json!(st);
        }
        s.to_string()
    };
    std::fs::write(
        dir.join("pets.addPet.request.schema.json"),
        schema("POST", None),
    )
    .unwrap();
    std::fs::write(
        dir.join("pets.listPets.200.schema.json"),
        schema("GET", Some("200")),
    )
    .unwrap();
    let (service, _) = LspService::new(HurlLanguageServer::new);
    let server = service.inner();
    let cache = server.load_schemas(root);
    assert_eq!(cache.request_schemas.len(), 1);
    assert_eq!(cache.response_schemas.len(), 1);
    let found = server.find_schema(
        &cache.request_schemas,
        "{{host}}/pets",
        Some("application/json"),
        Some("POST"),
    );
    assert!(
        found.is_some(),
        "the POST body schema matches {{host}}/pets"
    );
    assert!(server
        .find_schema(&cache.request_schemas, "{{host}}/pets", None, Some("GET"))
        .is_none());
}

/// A schema written after the first read but before the client watches files sends no
/// event, so the server reads schemas again once the client has answered.
#[tokio::test]
async fn schemas_written_before_the_watcher_starts_are_found() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join(".hurl/schemas/request");
    std::fs::create_dir_all(&dir).unwrap();
    let key = tmp.path().to_string_lossy().to_string();
    let (service, socket) = LspService::new(HurlLanguageServer::new);
    // No client answers here, so registering the watcher fails at once.
    drop(socket);
    let server = service.inner();
    let schemas = |s: &HurlLanguageServer| {
        s.schemas
            .entry(key.clone())
            .or_insert_with(|| s.load_schemas(tmp.path()))
            .request_schemas
            .len()
    };
    assert_eq!(schemas(server), 0);
    std::fs::write(dir.join("pets.schema.json"), r#"{"type": "object"}"#).unwrap();
    assert_eq!(schemas(server), 0, "read once");
    server.initialized(InitializedParams {}).await;
    assert_eq!(schemas(server), 1);
}

#[test]
fn completes_xpath_and_headers_from_a_v3_cache() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    std::fs::create_dir_all(root.join(".hurl/cache")).unwrap();
    let src = "GET http://x/feed\nHTTP 200\n[Asserts]\nxpath \"/rss/channel/\nheader \"Con\nxpath \"//ti\n";
    std::fs::write(root.join("feed.hurl"), src).unwrap();
    let cache = json!({"version": 3, "file": "feed.hurl", "timestamp": "t", "success": true, "time_ms": 1,
        "entries": [{"index": 1, "line": 1, "end_line": 0, "request": "GET http://x/feed", "success": true,
            "status": 200, "time_ms": 1, "asserts": [], "captures": [], "name": "feed",
            "started_at": "2026-12-14T00:00:00Z", "variables": [{"name": "host", "source": ".hurl/.env"}],
            "response": {"headers": [{"name": "Content-Type", "value": "application/rss+xml"}],
                "body": "<rss><channel><title>T</title><item><title>A</title></item><link/></channel></rss>"}}]});
    std::fs::write(root.join(".hurl/cache/feed.hurl.json"), cache.to_string()).unwrap();
    let uri = Url::from_file_path(root.join("feed.hurl")).unwrap();
    let (service, _) = LspService::new(HurlLanguageServer::new);
    let labels = |line: u32, ch: u32| -> Vec<String> {
        service
            .inner()
            .cached_jsonpath_completions(&uri, src, Position::new(line, ch))
            .unwrap_or_default()
            .into_iter()
            .map(|i| i.label)
            .collect()
    };
    assert_eq!(labels(3, 20), vec!["item", "link", "title"]);
    assert_eq!(labels(4, 11), vec!["Content-Type"]);
    assert_eq!(labels(5, 11), vec!["title"]);
    // An edited request (stale content hash) still completes from its last response.
    let edited =
        "GET http://x/one\nHTTP 200\n\nGET http://x/feed\nHTTP 200\n[Asserts]\nheader \"\"\n";
    std::fs::write(root.join("feed.hurl"), edited).unwrap();
    let stale = json!({"version": 3, "file": "feed.hurl", "timestamp": "t", "success": true, "time_ms": 1,
        "entries": [
            {"index": 1, "line": 1, "end_line": 3, "content_hash": "old", "request": "GET http://x/one", "success": true,
             "status": 200, "time_ms": 1, "asserts": [], "captures": [], "response": {"headers": [{"name": "X-One", "value": "1"}]}},
            {"index": 2, "line": 3, "end_line": 6, "content_hash": "old", "request": "GET http://x/feed", "success": true,
             "status": 200, "time_ms": 1, "asserts": [], "captures": [], "response": {"headers": [{"name": "ETag", "value": "w/1"}]}}]});
    std::fs::write(root.join(".hurl/cache/feed.hurl.json"), stale.to_string()).unwrap();
    let items: Vec<String> = service
        .inner()
        .cached_jsonpath_completions(&uri, edited, Position::new(6, 8))
        .unwrap()
        .into_iter()
        .map(|i| i.label)
        .collect();
    assert_eq!(items, vec!["ETag"]);
    // No cached response: nothing rather than keywords.
    std::fs::remove_file(root.join(".hurl/cache/feed.hurl.json")).unwrap();
    assert_eq!(
        service
            .inner()
            .cached_jsonpath_completions(&uri, edited, Position::new(6, 8))
            .map(|v| v.len()),
        Some(0)
    );
}

#[test]
fn required_secrets_are_defined_and_masked() {
    let tmp = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(tmp.path().join(".hurl")).unwrap();
    std::fs::write(
        tmp.path().join(".hurl/settings.json"),
        r#"{ "variables": { "requiredSecrets": ["api_key"] } }"#,
    )
    .unwrap();
    let (service, _) = LspService::new(HurlLanguageServer::new);
    let vars = service.inner().load_all_variables(tmp.path());
    let info = vars.get("api_key").expect("api_key defined");
    assert!(info.sources.iter().all(|l| l.value == "<secret>"));
}

#[test]
fn url_pattern_empty() {
    assert!(match_pattern_parts(&[], &[]));
}

/// Any non-ASCII character before the cursor used to panic (a UTF-16 column used as
/// a byte index), which killed the server.
#[tokio::test]
async fn every_position_of_non_ascii_lines_is_answered() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".hurl")).unwrap();
    let text = "\u{feff}# 🚀 é\nGET {{host}}/🚀/é?q=𝕏\nX-Ü: 👍🏽 {{host}}\n{\"😀\": \"𝕏\"}\nHTTP 200\n[Asserts]\njsonpath \"$.😀\" == \"𝕏\"\n# @before 🚀.js\nGET http://x/é 🚀 {\n";
    let uri = Url::from_file_path(dir.path().join("u.hurl")).unwrap();
    let (service, _) = LspService::new(HurlLanguageServer::new);
    let server = service.inner();
    server
        .did_open(DidOpenTextDocumentParams {
            text_document: TextDocumentItem::new(uri.clone(), "hurl".into(), 1, text.into()),
        })
        .await;
    let _ = server.get_diagnostics(&uri, text).await;
    for (line, l) in text.lines().enumerate() {
        for character in 0..=(l.encode_utf16().count() as u32 + 1) {
            let at = TextDocumentPositionParams::new(
                TextDocumentIdentifier::new(uri.clone()),
                Position::new(line as u32, character),
            );
            let _ = server
                .hover(HoverParams {
                    text_document_position_params: at.clone(),
                    work_done_progress_params: Default::default(),
                })
                .await;
            let _ = server
                .completion(CompletionParams {
                    text_document_position: at.clone(),
                    work_done_progress_params: Default::default(),
                    partial_result_params: Default::default(),
                    context: None,
                })
                .await;
            let _ = server
                .goto_definition(GotoDefinitionParams {
                    text_document_position_params: at,
                    work_done_progress_params: Default::default(),
                    partial_result_params: Default::default(),
                })
                .await;
        }
    }
}

/// The variables view's data: every variable with its sources, highest first, and the
/// levels nearest first; secrets masked.
#[tokio::test]
async fn variables_request_lists_every_level_and_what_wins() {
    let tmp = tempfile::tempdir().unwrap();
    let ws = tmp.path();
    std::fs::create_dir_all(ws.join(".git")).unwrap();
    std::fs::create_dir_all(ws.join(".hurl")).unwrap();
    std::fs::write(ws.join(".hurl/.env"), "host=https://ws\nregion=eu\n").unwrap();
    std::fs::create_dir_all(ws.join("pets/.hurl")).unwrap();
    std::fs::write(ws.join("pets/.hurl/.env"), "host=https://pets\n").unwrap();
    std::fs::write(
        ws.join("pets/.hurl/settings.json"),
        r#"{"variables": {"secrets": {"token": "s3cret"}}}"#,
    )
    .unwrap();
    let (service, _) = LspService::new(HurlLanguageServer::new);
    let server = service.inner();
    let root = ws.join("pets");
    let v = server
        .variables_request(VariablesParams {
            root: root.to_string_lossy().to_string(),
        })
        .await
        .unwrap();
    let levels: Vec<&str> = v["levels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|l| l.as_str().unwrap())
        .collect();
    assert_eq!(levels, vec![root.to_str().unwrap(), ws.to_str().unwrap()]);
    let var = |n: &str| {
        v["variables"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["name"] == n)
            .cloned()
            .unwrap_or_else(|| panic!("{n} in {v}"))
    };
    let host = var("host");
    assert_eq!(
        host["sources"][0]["value"], "https://pets",
        "the nearest level wins"
    );
    assert_eq!(host["sources"][0]["dir"], root.to_str().unwrap());
    assert_eq!(host["sources"][1]["value"], "https://ws");
    assert_eq!(host["sources"][1]["dir"], ws.to_str().unwrap());
    assert_eq!(var("region")["sources"][0]["dir"], ws.to_str().unwrap());
    let token = var("token");
    assert_eq!(token["sources"][0]["secret"], true);
    assert!(!token.to_string().contains("s3cret"), "secrets are masked");
}

/// After a method, the API's endpoints for that method come from the synced
/// descriptions, with path parameters as tab stops.
#[tokio::test]
async fn endpoints_from_the_api_description_complete_after_the_method() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join(".hurl/schemas")).unwrap();
    std::fs::write(dir.path().join(".hurl/.env"), "base_url=http://localhost\n").unwrap();
    std::fs::write(
        dir.path().join(".hurl/schemas/operations.json"),
        r#"{"sources":[{"name":"pets","hostVariable":"pets_host"}],"operations":[{"id":"getPet","source":"pets","method":"GET","path":"/pets/{petId}"},{"id":"addPet","method":"POST","path":"/pets"}]}"#,
    )
    .unwrap();
    let uri = Url::from_file_path(dir.path().join("u.hurl")).unwrap();
    let (service, _) = LspService::new(HurlLanguageServer::new);
    let server = service.inner();
    let complete = |text: &'static str| {
        let uri = uri.clone();
        async move {
            // `|` marks the cursor (else the end of the line).
            let at_col = text.find('|').unwrap_or(text.len());
            let text = text.replace('|', "");
            server
                .did_open(DidOpenTextDocumentParams {
                    text_document: TextDocumentItem::new(uri.clone(), "hurl".into(), 1, text),
                })
                .await;
            let at = TextDocumentPositionParams::new(
                TextDocumentIdentifier::new(uri),
                Position::new(0, at_col as u32),
            );
            let items = match server
                .completion(CompletionParams {
                    text_document_position: at,
                    work_done_progress_params: Default::default(),
                    partial_result_params: Default::default(),
                    context: None,
                })
                .await
                .unwrap()
            {
                Some(CompletionResponse::Array(items)) => items,
                Some(CompletionResponse::List(list)) => list.items,
                None => vec![],
            };
            items
                .into_iter()
                .filter(|i| i.detail.as_deref().is_some_and(|d| d.ends_with("(API)")))
                .map(|i| match i.text_edit {
                    Some(CompletionTextEdit::Edit(e)) => (
                        i.label,
                        i.filter_text.unwrap_or_default(),
                        e.new_text,
                        e.range.start.character,
                    ),
                    _ => (i.label, String::new(), String::new(), 0),
                })
                .collect::<Vec<_>>()
        }
    };
    let s = |a: &str, b: &str, c: &str, d: u32| (a.to_string(), b.to_string(), c.to_string(), d);
    // The source's host variable; path parameters as tab stops.
    assert_eq!(
        complete("GET ").await,
        vec![s(
            "/pets/{petId}",
            "/pets/{petId}",
            "{{pets_host}}/pets/${1:petId}",
            4
        )]
    );
    // Typed without a slash: matched without it (Neovim filters by prefix).
    assert_eq!(
        complete("GET pe").await,
        vec![s(
            "/pets/{petId}",
            "pets/{petId}",
            "{{pets_host}}/pets/${1:petId}",
            4
        )]
    );
    // No host variable for the source: the project's base URL variable, always put in.
    assert_eq!(
        complete("POST /p").await,
        vec![s("/pets", "/pets", "{{base_url}}/pets", 5)]
    );
    // Not inside a variable being typed, nor in front of the rest of a URL.
    assert!(complete("POST {{b").await.is_empty());
    assert!(complete("POST {{base_url}}").await.len() == 1);
    assert!(complete("GET {{|nope}}/pets/1").await.is_empty());
}
