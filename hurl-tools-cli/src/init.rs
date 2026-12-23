//! Project initialization command.

use crate::adopt::{self, Existing};
use anyhow::{Context, Result};
use hurl_runner::git_ignore::HURL_GITIGNORE;
use std::fs;
use std::path::Path;

/// JSON Schema for `.hurl/settings.json`, written into each project so editors validate it offline.
const SETTINGS_SCHEMA: &str =
    include_str!("../../editors/vscode/schemas/hurl.settings.schema.json");

/// A new project's settings. `host` lives in .env; the profiles start at the same URL
/// (picking one changes nothing until you point it at its own server).
const SETTINGS_JSON: &str = r#"{
  "$schema": "./schemas/settings.schema.json",
  "files": {
    "patterns": ["**/*.hurl"]
  },
  "profiles": {
    "dev": {
      "variables": {
        "host": "{{BASE_URL}}"
      }
    },
    "staging": {
      "variables": {
        "host": "{{BASE_URL}}"
      }
    }
  }
}
"#;

/// The URL of a project created without one.
pub const NO_URL: &str = "https://api.example.com";

/// Initialize a new Hurl project with config files and optional examples. A folder that
/// already has Hurl files gets settings that fit them, and no example.
pub fn init_project(path: &Path, base_url: &str, examples: bool) -> Result<()> {
    if !path.exists() {
        fs::create_dir_all(path)
            .with_context(|| format!("Failed to create directory: {}", path.display()))?;
    }

    let existing = adopt::look(path);

    // Create .hurl directory structure
    let hurl_dir = path.join(".hurl");
    fs::create_dir_all(&hurl_dir)?;
    println!("Created: {}", hurl_dir.display());

    // Create .hurl/.env file
    let env_path = hurl_dir.join(".env");
    if !env_path.exists() {
        let env_content = format!(
            "# Hurl Environment Variables\n\
             # These variables are automatically loaded by hurl-tools run\n\n{}",
            match &existing {
                Some(found) => env_lines(found, base_url),
                None => format!("host={base_url}\n"),
            }
        );
        fs::write(&env_path, env_content)?;
        println!("Created: {}", env_path.display());
    } else {
        println!("Skipped (exists): {}", env_path.display());
    }

    // Create .hurl/settings.json
    let settings_path = hurl_dir.join("settings.json");
    if !settings_path.exists() {
        let url = serde_json::to_string(base_url)?;
        let url = &url[1..url.len() - 1];
        let text = match &existing {
            Some(found) => settings_for(found)?,
            None => SETTINGS_JSON.replace("{{BASE_URL}}", url),
        };
        fs::write(&settings_path, text)?;
        println!("Created: {}", settings_path.display());
    } else {
        println!("Skipped (exists): {}", settings_path.display());
    }

    // Create schemas directory
    let schemas_dir = hurl_dir.join("schemas");
    fs::create_dir_all(schemas_dir.join("request"))?;

    // Create .hurl/cache directory
    let cache_dir = hurl_dir.join("cache");
    fs::create_dir_all(&cache_dir)?;

    // Settings schema, referenced by settings.json's "$schema"
    let schema_path = hurl_dir.join("schemas").join("settings.schema.json");
    if !schema_path.exists() {
        fs::write(&schema_path, SETTINGS_SCHEMA)?;
        println!("Created: {}", schema_path.display());
    }

    // .hurl/.gitignore works when the project is embedded in an existing repo
    let hurl_gitignore = hurl_dir.join(".gitignore");
    if !hurl_gitignore.exists() {
        fs::write(&hurl_gitignore, HURL_GITIGNORE)?;
        println!("Created: {}", hurl_gitignore.display());
    }

    // Create .gitignore for a standalone project; inside an existing git repo,
    // .hurl/.gitignore is enough and the repo's own files stay untouched.
    let gitignore_path = path.join(".gitignore");
    let in_repo = path
        .canonicalize()
        .ok()
        .is_some_and(|p| p.ancestors().any(|a| a.join(".git").exists()));
    if !gitignore_path.exists() && !in_repo {
        let gitignore_content = "\
# Hurl cache and run history (auto-generated)\n\
.hurl/cache/\n\
.hurl/history/\n\
.hurl/.env.cache*\n\
.hurl/.env.local\n";
        fs::write(&gitignore_path, gitignore_content)?;
        println!("Created: {}", gitignore_path.display());
    }

    // Create example files if requested
    if examples && existing.is_none() {
        let example_path = path.join("example.hurl");
        if !example_path.exists() {
            let example_content = if is_jsonplaceholder(base_url) {
                JSONPLACEHOLDER_EXAMPLE
            } else {
                GENERIC_EXAMPLE
            };
            fs::write(&example_path, example_content)?;
            println!("Created: {}", example_path.display());
        }
    }

    println!("\nHurl project initialized!");
    if let Some(found) = &existing {
        print_found(found);
        return Ok(());
    }
    println!("\nNext steps:");
    println!("  1. Edit .hurl/.env to set your API base URL ({{{{host}}}})");
    println!("  2. Create .hurl test files");
    println!("  3. Run tests with: hurl-tools run");
    if !examples {
        println!("\nTip: Use --examples to create a sample test file");
    }

    Ok(())
}

/// Settings for files that were here before: every one of them, with their variable files.
fn settings_for(found: &Existing) -> Result<String> {
    let mut settings = serde_json::json!({
        "$schema": "./schemas/settings.schema.json",
        "files": { "patterns": ["**/*.hurl"] },
    });
    if !found.variable_files.is_empty() {
        settings["variables"] = serde_json::json!({ "files": found.variable_files });
    }
    Ok(serde_json::to_string_pretty(&settings)? + "\n")
}

/// The values the repo passes with `--variable`, then the names it gives no value.
fn env_lines(found: &Existing, base_url: &str) -> String {
    let mut out = String::new();
    if !found.values.is_empty() {
        out.push_str("# Passed with --variable in this repo's scripts\n");
        for (name, value) in &found.values {
            out.push_str(&format!("{name}={value}\n"));
        }
        out.push('\n');
    }
    let mut missing: Vec<&str> = found.missing.iter().map(String::as_str).collect();
    if base_url != NO_URL && found.missing.contains("host") {
        out.push_str(&format!("host={base_url}\n\n"));
        missing.retain(|n| *n != "host");
    }
    if !missing.is_empty() {
        out.push_str(
            "# Used in your Hurl files, with no value found. Private ones go in .env.local\n",
        );
        for name in missing {
            out.push_str(&format!("# {name}=\n"));
        }
    }
    out
}

fn print_found(found: &Existing) {
    let n = found.hurl_files;
    println!(
        "\nFound {n} Hurl file{}. Nothing in them changed.",
        if n == 1 { "" } else { "s" }
    );
    for f in &found.variable_files {
        println!("  Variables from {f}");
    }
    for f in &found.other_files {
        println!("  Not loaded: {f}, which gives the same variables other values");
    }
    if !found.values.is_empty() {
        let names: Vec<_> = found.values.keys().map(String::as_str).collect();
        println!("  From --variable in your scripts: {}", names.join(", "));
    }
    if !found.missing.is_empty() {
        let names: Vec<_> = found.missing.iter().map(String::as_str).collect();
        println!("  Still need a value in .hurl/.env: {}", names.join(", "));
    }
    println!("\nRun them with: hurl-tools run");
}

/// The full sample suite only works against JSONPlaceholder's paths and data.
fn is_jsonplaceholder(base_url: &str) -> bool {
    base_url.contains("jsonplaceholder.typicode.com")
}

/// A first request for any other API: it passes whatever the base URL answers.
const GENERIC_EXAMPLE: &str = r#"# A first request against {{host}}, the base URL in .hurl/.env.
# Run it with: hurl-tools run example.hurl
# Then change the path, set the status you expect (HTTP 200) and add asserts:
# https://hurl.dev/docs/asserting-response.html

GET {{host}}
HTTP *
"#;

const JSONPLACEHOLDER_EXAMPLE: &str = r#"# JSONPlaceholder API Tests
# https://jsonplaceholder.typicode.com
# Run with: hurl-tools run example.hurl

# ===== List Posts =====

GET {{host}}/posts
HTTP 200
[Asserts]
jsonpath "$" isCollection
jsonpath "$" count == 100
jsonpath "$[0].userId" isInteger
jsonpath "$[0].title" isString
duration < 2000

# ===== Get Single Post =====

GET {{host}}/posts/1
HTTP 200
[Asserts]
jsonpath "$.id" == 1
jsonpath "$.userId" == 1
jsonpath "$.title" isString
jsonpath "$.body" isString

# ===== Filter Posts by User =====

GET {{host}}/posts
[Query]
userId: 1
HTTP 200
[Asserts]
jsonpath "$" count == 10

# ===== Create a Post =====

POST {{host}}/posts
Content-Type: application/json
{
  "title": "My Test Post",
  "body": "This is a test post created by Hurl.",
  "userId": 1
}
HTTP 201
[Captures]
post_id: jsonpath "$.id"
[Asserts]
jsonpath "$.id" isInteger
jsonpath "$.title" == "My Test Post"

# ===== Update the Post =====

PUT {{host}}/posts/{{post_id}}
Content-Type: application/json
{
  "id": {{post_id}},
  "title": "Updated Post Title",
  "body": "This post has been updated.",
  "userId": 1
}
HTTP 200
[Asserts]
jsonpath "$.title" == "Updated Post Title"

# ===== Delete the Post =====

DELETE {{host}}/posts/{{post_id}}
HTTP 200

# ===== Get Comments =====

GET {{host}}/comments
[Query]
postId: 1
HTTP 200
[Asserts]
jsonpath "$" count == 5
jsonpath "$[0].email" matches "^.+@.+\\..+$"

# ===== Get User Profile =====

GET {{host}}/users/1
HTTP 200
[Asserts]
jsonpath "$.name" == "Leanne Graham"
jsonpath "$.username" == "Bret"
jsonpath "$.address.city" isString
"#;

#[cfg(test)]
mod tests {
    //! Regression test suite. Do not modify existing tests — only add new ones for new features.

    use super::*;
    use tempfile::TempDir;

    #[test]
    fn an_initialized_project_passes_check() {
        let tmp = tempfile::tempdir().unwrap();
        init_project(tmp.path(), "http://x", true).unwrap();
        let findings = crate::check::check_project(tmp.path());
        assert!(findings.is_empty(), "{findings:#?}");
    }

    #[test]
    fn init_creates_hurl_dir() {
        let tmp = TempDir::new().unwrap();
        init_project(tmp.path(), "http://localhost:8080", false).unwrap();
        assert!(tmp.path().join(".hurl").is_dir());
    }

    #[test]
    fn init_creates_env_file() {
        let tmp = TempDir::new().unwrap();
        init_project(tmp.path(), "http://localhost:8080", false).unwrap();
        let env_path = tmp.path().join(".hurl/.env");
        assert!(env_path.exists());
        let content = std::fs::read_to_string(&env_path).unwrap();
        assert!(content.contains("host="));
    }

    #[test]
    fn init_creates_settings_json() {
        let tmp = TempDir::new().unwrap();
        init_project(tmp.path(), "http://localhost:8080", false).unwrap();
        let settings_path = tmp.path().join(".hurl/settings.json");
        assert!(settings_path.exists());
        let content = std::fs::read_to_string(&settings_path).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&content).unwrap();
        assert!(parsed.get("$schema").is_some());
    }

    #[test]
    fn init_leaves_redirects_as_hurl_has_them() {
        let tmp = TempDir::new().unwrap();
        init_project(tmp.path(), "http://localhost:8080", false).unwrap();
        let content = std::fs::read_to_string(tmp.path().join(".hurl/settings.json")).unwrap();
        let parsed: serde_json::Value = serde_json::from_str(&content).unwrap();
        assert!(parsed["http"]["location"].is_null());
    }

    #[test]
    fn init_creates_schemas_dir() {
        let tmp = TempDir::new().unwrap();
        init_project(tmp.path(), "http://localhost:8080", false).unwrap();
        assert!(tmp.path().join(".hurl/schemas/request").is_dir());
    }

    #[test]
    fn init_creates_cache_dir() {
        let tmp = TempDir::new().unwrap();
        init_project(tmp.path(), "http://localhost:8080", false).unwrap();
        assert!(tmp.path().join(".hurl/cache").is_dir());
    }

    #[test]
    fn init_creates_gitignore() {
        let tmp = TempDir::new().unwrap();
        init_project(tmp.path(), "http://localhost:8080", false).unwrap();
        let gitignore_path = tmp.path().join(".gitignore");
        assert!(gitignore_path.exists());
        let content = std::fs::read_to_string(&gitignore_path).unwrap();
        assert!(content.contains(".hurl/cache/"));
    }

    #[test]
    fn init_embedded_keeps_existing_gitignore_and_ignores_local_files() {
        let tmp = TempDir::new().unwrap();
        std::fs::write(tmp.path().join(".gitignore"), "node_modules/\n").unwrap();
        init_project(tmp.path(), "http://localhost:8080", false).unwrap();
        assert_eq!(
            std::fs::read_to_string(tmp.path().join(".gitignore")).unwrap(),
            "node_modules/\n"
        );
        let local = std::fs::read_to_string(tmp.path().join(".hurl/.gitignore")).unwrap();
        assert!(
            local.contains(".env.local")
                && local.contains(".env.cache")
                && local.contains("cache/")
        );
    }

    #[test]
    fn init_inside_git_repo_adds_no_gitignore_to_the_subfolder() {
        let tmp = TempDir::new().unwrap();
        std::fs::create_dir(tmp.path().join(".git")).unwrap();
        let dir = tmp.path().join("api-tests");
        init_project(&dir, "http://localhost:8080", false).unwrap();
        assert!(!dir.join(".gitignore").exists());
        assert!(dir.join(".hurl/.gitignore").exists());
    }

    #[test]
    fn init_writes_local_settings_schema() {
        let tmp = TempDir::new().unwrap();
        init_project(tmp.path(), "http://localhost:8080", false).unwrap();
        let settings: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(tmp.path().join(".hurl/settings.json")).unwrap(),
        )
        .unwrap();
        assert_eq!(settings["$schema"], "./schemas/settings.schema.json");
        let schema: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(tmp.path().join(".hurl/schemas/settings.schema.json"))
                .unwrap(),
        )
        .unwrap();
        assert!(schema["properties"]["variables"]["properties"]["requiredSecrets"].is_object());
    }

    #[test]
    fn init_with_examples() {
        let tmp = TempDir::new().unwrap();
        init_project(tmp.path(), "http://localhost:8080", true).unwrap();
        assert!(tmp.path().join("example.hurl").exists());
    }

    #[test]
    fn init_keeps_host_in_env_only_and_runs_every_file() {
        let tmp = TempDir::new().unwrap();
        init_project(tmp.path(), "http://localhost:8080", false).unwrap();
        let settings: serde_json::Value = serde_json::from_str(
            &std::fs::read_to_string(tmp.path().join(".hurl/settings.json")).unwrap(),
        )
        .unwrap();
        assert!(settings["variables"]["inline"]["host"].is_null());
        assert_eq!(
            settings["files"]["patterns"],
            serde_json::json!(["**/*.hurl"])
        );
    }

    #[test]
    fn init_example_fits_the_base_url() {
        let own = TempDir::new().unwrap();
        init_project(own.path(), "http://localhost:8080", true).unwrap();
        let text = std::fs::read_to_string(own.path().join("example.hurl")).unwrap();
        assert!(text.contains("GET {{host}}\nHTTP *"));
        assert!(!text.contains("/posts"));
        let demo = TempDir::new().unwrap();
        init_project(demo.path(), "https://jsonplaceholder.typicode.com", true).unwrap();
        let text = std::fs::read_to_string(demo.path().join("example.hurl")).unwrap();
        assert!(text.contains("GET {{host}}/posts"));
    }

    #[test]
    fn init_fits_the_hurl_files_that_are_already_there() {
        let tmp = TempDir::new().unwrap();
        let write = |name: &str, text: &str| std::fs::write(tmp.path().join(name), text).unwrap();
        write(
            "a.hurl",
            "GET {{url}}/{{tenant}}\nX-Key: {{key}}\nHTTP 200\n",
        );
        write("vars.env", "url=http://localhost:1\n");
        write(
            "run.sh",
            "hurl --variables-file vars.env --variable tenant=acme --variable key=$KEY *.hurl\n",
        );
        init_project(tmp.path(), NO_URL, true).unwrap();
        let read = |name: &str| std::fs::read_to_string(tmp.path().join(name)).unwrap();
        let settings: serde_json::Value =
            serde_json::from_str(&read(".hurl/settings.json")).unwrap();
        assert_eq!(
            settings["variables"]["files"],
            serde_json::json!(["vars.env"])
        );
        assert!(settings["profiles"].is_null());
        let env = read(".hurl/.env");
        assert!(
            env.contains("\ntenant=acme\n") && env.contains("\n# key=\n"),
            "{env}"
        );
        assert!(!env.contains("host"), "{env}");
        assert!(!tmp.path().join("example.hurl").exists());
    }
}
