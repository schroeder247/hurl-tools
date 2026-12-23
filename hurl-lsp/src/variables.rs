//! A project's variables: where each value comes from, and what the editor shows about it.

use crate::{log, HurlLanguageServer};
use globwalk::GlobWalkerBuilder;
use hurl_project::levels::{self, Level};
use hurl_project::profile_files::{capture_file, capture_file_name};
use hurl_project::requests::{begins_request, outside_bodies};
use hurl_project::{dotenv, jsonc, variables};
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use tower_lsp::lsp_types::*;

pub(crate) const MAX_SEARCH_DEPTH: usize = 4;

/// Environment file patterns to search for variables.
const ENV_FILE_PATTERNS: &[&str] = &[".hurl/.env", ".hurl/.env.local", ".hurl/.env.*"];

/// Config from hurl.settings.json (JSON) or hurl.config (TOML)
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HurlConfig {
    #[serde(default)]
    variables: HurlConfigVariables,
    #[serde(default)]
    profiles: HashMap<String, ProfileConfig>,
}

#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct HurlConfigVariables {
    /// For JSON: explicit "inline" object. For TOML: we handle separately.
    #[serde(default)]
    inline: HashMap<String, serde_json::Value>,
    #[serde(default)]
    files: Vec<PathBuf>,
    #[serde(default)]
    secrets: HashMap<String, serde_json::Value>,
    #[serde(alias = "secrets_file", alias = "secretsFile")]
    #[serde(default)]
    secrets_file: Option<PathBuf>,
    /// Names of secrets each user provides (editor keychain or `HURL_SECRET_<name>`).
    #[serde(default, alias = "required_secrets")]
    required_secrets: Vec<String>,
}

/// Profile-specific configuration.
#[derive(Debug, Default, Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProfileConfig {
    #[serde(default)]
    variables: HashMap<String, serde_json::Value>,
    /// Read by the runner; parsed here so profiles with it still load.
    #[serde(default)]
    #[allow(dead_code)]
    insecure: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum VariableSource {
    System,                    // From system environment (lowest priority)
    EnvFile,                   // From .env, .env.local, etc.
    EnvCache,                  // From .env.cache or .env.cache.<profile> (captured variables)
    HurlConfigFile,            // From file listed in hurl.config [variables] files
    HurlConfigProfile(String), // From a profile in hurl.config that isn't selected
    SelectedProfile(String),   // From the profile the project runs with
    HurlConfig,                // From hurl.config [variables] inline
    HurlConfigSecret,          // From hurl.config [variables] secrets
    HurlOption,                // From [Options] variable: in a .hurl file
    HurlCapture,               // From [Captures] in a .hurl file (highest priority)
}

impl VariableSource {
    pub(crate) fn display(&self) -> String {
        match self {
            VariableSource::System => "system env".to_string(),
            VariableSource::EnvFile => ".env".to_string(),
            VariableSource::EnvCache => ".env.cache".to_string(),
            VariableSource::HurlConfigFile => "variables file".to_string(),
            VariableSource::HurlConfigProfile(name) => format!("profile: {} (not selected)", name),
            VariableSource::SelectedProfile(name) => format!("profile: {}", name),
            VariableSource::HurlConfig => "hurl.settings".to_string(),
            VariableSource::HurlConfigSecret => "secret".to_string(),
            VariableSource::HurlOption => "[Options]".to_string(),
            VariableSource::HurlCapture => "[Captures]".to_string(),
        }
    }

    /// Returns the priority (higher = takes precedence)
    pub(crate) fn priority(&self) -> u8 {
        match self {
            VariableSource::System => 0,
            VariableSource::EnvFile => 1,
            VariableSource::EnvCache => 2,
            VariableSource::HurlConfigFile => 3,
            VariableSource::HurlConfigProfile(_) => 4,
            VariableSource::SelectedProfile(_) => 5,
            VariableSource::HurlConfig => 5,
            VariableSource::HurlConfigSecret => 5,
            VariableSource::HurlOption => 6,
            VariableSource::HurlCapture => 7,
        }
    }
}

#[derive(Debug, Clone)]
pub(crate) struct VariableLocation {
    pub(crate) uri: Url,
    pub(crate) line: u32,
    pub(crate) column: u32,
    pub(crate) value: String,
    pub(crate) source: VariableSource,
    /// File name for display (cached to avoid repeated parsing)
    pub(crate) file_name: String,
    /// The workspace level the value comes from, 1 for the outermost and higher for
    /// nearer ones; 0 for values that belong to no level (system env, inactive env files).
    pub(crate) level: usize,
}

impl VariableLocation {
    /// Precedence, higher wins. The nearest workspace level wins over the ones above it,
    /// whatever the kind of source, as in the runner; within a level, the kind decides
    /// (settings over `.env`). Values in the `.hurl` files themselves win over all levels.
    fn rank(&self) -> (u8, usize, u8) {
        match self.source {
            // The selected profile wins over every level, as in the runner; the
            // file's own [Options] and captures still win over it.
            VariableSource::HurlOption
            | VariableSource::HurlCapture
            | VariableSource::SelectedProfile(_) => (2, 0, self.source.priority()),
            // Profiles the project doesn't run with come last: listed, never the value
            // unless nothing else sets it.
            VariableSource::HurlConfigProfile(_) => (0, 0, self.source.priority()),
            _ => (1, self.level, self.source.priority()),
        }
    }
}

/// All known sources for a variable, sorted by priority (highest first).
#[derive(Debug, Clone)]
pub(crate) struct VariableInfo {
    /// All sources sorted by priority descending (index 0 = effective)
    pub(crate) sources: Vec<VariableLocation>,
}

impl VariableInfo {
    pub(crate) fn new() -> Self {
        Self {
            sources: Vec::new(),
        }
    }

    /// Adds a source and maintains priority order (highest first)
    /// Deduplicates by file path - if same file already exists, update it
    pub(crate) fn add_source(&mut self, loc: VariableLocation) {
        // Check for existing source from the same file and source type
        if let Some(existing) = self
            .sources
            .iter_mut()
            .find(|s| s.uri == loc.uri && s.source == loc.source)
        {
            // Update existing source with new value
            existing.value = loc.value;
            existing.line = loc.line;
            return;
        }

        // Insert maintaining descending priority order. Among sources of the same kind
        // the one added last wins: levels load from the workspace down, so the nearest
        // level wins, as in the runner (and `.env.local` over `.env`).
        let rank = loc.rank();
        let pos = self
            .sources
            .iter()
            .position(|s| s.rank() <= rank)
            .unwrap_or(self.sources.len());
        self.sources.insert(pos, loc);
    }

    /// Returns the effective (highest priority) location
    pub(crate) fn effective(&self) -> Option<&VariableLocation> {
        self.sources.first()
    }

    /// Returns all sources for precedence display
    pub(crate) fn all_sources(&self) -> &[VariableLocation] {
        &self.sources
    }
}

/// The key a project root is stored under: its path as text, with Windows drive letters
/// and separators in one form, so the client's path and the server's match.
pub(crate) fn root_key(root: &Path) -> String {
    let s = root.to_string_lossy().to_string();
    if cfg!(windows) {
        s.replace('/', "\\").to_lowercase()
    } else {
        s
    }
}

/// Files whose content defines variables: `.env` files, `settings.json` and `.hurl` files
/// (captures, `[Options]`).
pub(crate) fn defines_variables(path: &str) -> bool {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.ends_with(".hurl")
        || name == ".env"
        || name.starts_with(".env.")
        || (name == "settings.json" && path.contains("/.hurl/"))
}

/// Parameters of the `hurl/variables` request.
#[derive(Debug, Deserialize)]
pub struct VariablesParams {
    /// The project root (the folder holding `.hurl/`).
    pub root: String,
}

/// Parameters of the `hurl/activeProfile` notification.
#[derive(Debug, Deserialize)]
pub struct ActiveProfileParams {
    /// The project root (the folder holding `.hurl/`).
    pub root: String,
    /// The selected profile; null or absent for none.
    #[serde(default)]
    pub profile: Option<String>,
}

/// Names that `[Captures]` sections of `content` define.
pub(crate) fn captured_names(content: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut in_captures = false;
    let lines: Vec<&str> = content.lines().collect();
    for (l, outside) in lines.iter().zip(outside_bodies(&lines)) {
        if !outside {
            continue;
        }
        let t = l.trim();
        if t.starts_with('[') && t.ends_with(']') {
            in_captures = t == "[Captures]";
        } else if begins_request(l) || t.starts_with("HTTP") {
            in_captures = false;
        } else if in_captures {
            if let Some((name, _)) = t.split_once(':') {
                let name = name.trim();
                if !name.is_empty() && !name.starts_with('#') {
                    out.push(name.to_string());
                }
            }
        }
    }
    out
}

/// `loc`'s display name with the level folder in front (`orders/.hurl/.env`), so hovers
/// tell apart the same file name at different levels.
fn level_label(loc: &VariableLocation, level: &Path) -> String {
    let Ok(path) = loc.uri.to_file_path() else {
        return loc.file_name.clone();
    };
    let base = level.parent().unwrap_or(level);
    let (Ok(rel), Some(name)) = (path.strip_prefix(base), path.file_name()) else {
        return loc.file_name.clone();
    };
    let rel = rel.display().to_string().replace('\\', "/");
    loc.file_name.replacen(&*name.to_string_lossy(), &rel, 1)
}

/// The levels of the project at `root`, itself last, also when it has no `.hurl/` yet.
fn project_levels(root: &Path) -> Vec<Level> {
    let mut levels = levels::levels(root);
    if levels.last().is_none_or(|l| l.dir != root) {
        levels.push(Level {
            dir: root.to_path_buf(),
        });
    }
    levels
}

/// An env file that a run does not read unless `HURL_ENV` names it: `.env.staging`,
/// `.env.example`. Its values are still known (for completion), but they rank last.
fn is_inactive_env_file(file_name: &str, hurl_env: Option<&str>) -> bool {
    let Some(suffix) = file_name.strip_prefix(".env.") else {
        return false;
    };
    suffix != "local" && !is_capture_file(file_name) && Some(suffix) != hurl_env
}

/// A file with captured values, of any profile: `.env.cache`, `.env.cache.dev`.
fn is_capture_file(file_name: &str) -> bool {
    file_name
        .strip_prefix(".env.cache")
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// Maps a process environment variable to the Hurl variable it defines, as Hurl does:
/// `HURL_VARIABLE_x` and `HURL_SECRET_x` define `x` (a secret's value is masked). Other
/// `HURL_*` names are Hurl's options (`HURL_VERBOSE`) or hurl-tools' own (`HURL_TOOLS_LOG`)
/// and define no variable.
fn system_variable(key: &str, value: String) -> Option<(String, String)> {
    if let Some(name) = key.strip_prefix("HURL_SECRET_") {
        return (!name.is_empty()).then(|| (name.to_string(), "<secret>".to_string()));
    }
    let name = key.strip_prefix("HURL_VARIABLE_")?;
    (!name.is_empty()).then(|| (name.to_string(), value))
}

impl HurlLanguageServer {
    pub(crate) fn load_all_variables(&self, root: &Path) -> HashMap<String, VariableInfo> {
        let mut vars: HashMap<String, VariableInfo> = HashMap::new();

        // Helper to add a variable location
        let add_var =
            |vars: &mut HashMap<String, VariableInfo>, name: String, loc: VariableLocation| {
                vars.entry(name)
                    .or_insert_with(VariableInfo::new)
                    .add_source(loc);
            };

        // 0. Load from system environment - only HURL_ prefixed variables
        // Strip the HURL_ prefix so HURL_HOST becomes HOST
        for (key, value) in std::env::vars() {
            if let Some((var_name, value)) = system_variable(&key, value) {
                let loc = VariableLocation {
                    uri: Url::parse("env://system")
                        .unwrap_or_else(|_| Url::parse("file:///").unwrap()),
                    line: 0,
                    column: 0,
                    value,
                    source: VariableSource::System,
                    file_name: "system".to_string(),
                    level: 0,
                };
                add_var(&mut vars, var_name, loc);
            }
        }

        // 1–2. Each level from the workspace down to this project: .env files, the
        // capture cache, then settings. Later levels win, so the nearest one does.
        let levels = project_levels(root);
        // A list of files replaces the ones of upper levels, as in runs.
        let naming = variables::naming_level(&levels);
        let hurl_env = variables::hurl_env();
        let selected = self
            .active_profiles
            .get(&root_key(root))
            .map(|p| p.value().clone());
        for (i, level) in levels.iter().enumerate() {
            let level = level.dir.as_path();
            let mut level_vars = HashMap::new();
            self.load_level_into(level, naming == Some(i), &mut level_vars);
            // Runs read only the project's own captures, of the profile they run with.
            if level == root {
                self.load_captures_into(root, selected.as_deref(), &mut level_vars);
            }
            for (name, info) in level_vars {
                // Lowest first: among equals, the one added last wins.
                for mut loc in info.sources.into_iter().rev() {
                    if let VariableSource::HurlConfigProfile(p) = &loc.source {
                        if selected.as_deref() == Some(p.as_str()) {
                            loc.source = VariableSource::SelectedProfile(p.clone());
                        }
                    }
                    loc.level = if is_inactive_env_file(&loc.file_name, hurl_env.as_deref()) {
                        0
                    } else {
                        i + 1
                    };
                    if levels.len() > 1 {
                        // Say which level it is from: `.env` alone is ambiguous.
                        loc.file_name = level_label(&loc, level);
                    }
                    add_var(&mut vars, name.clone(), loc);
                }
            }
        }

        // 3. Extract from hurl files (captures, [Options] variable:)
        if let Ok(walker) = GlobWalkerBuilder::from_patterns(root, &["**/*.hurl"])
            .max_depth(MAX_SEARCH_DEPTH)
            .build()
        {
            for entry in walker.filter_map(|e| e.ok()) {
                if let Ok(content) = fs::read_to_string(entry.path()) {
                    if let Ok(uri) = Url::from_file_path(entry.path()) {
                        let file_name = entry
                            .path()
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_else(|| "file.hurl".to_string());
                        self.extract_hurl_variables_into(&content, &uri, &file_name, &mut vars);
                    }
                }
            }
        }

        vars
    }

    /// The values that runs with `profile` captured (see [`capture_file`]).
    fn load_captures_into(
        &self,
        root: &Path,
        profile: Option<&str>,
        vars: &mut HashMap<String, VariableInfo>,
    ) {
        let path = capture_file(root, profile);
        let (Ok(content), Ok(uri)) = (fs::read_to_string(&path), Url::from_file_path(&path)) else {
            return;
        };
        let name = capture_file_name(profile);
        self.parse_env_content_into(&content, &uri, &name, VariableSource::EnvCache, vars);
    }

    /// Variables of one level's `.hurl/`: env files and settings.
    /// `named`: also the files its settings name.
    fn load_level_into(&self, root: &Path, named: bool, vars: &mut HashMap<String, VariableInfo>) {
        for pattern in ENV_FILE_PATTERNS {
            if let Ok(walker) = GlobWalkerBuilder::from_patterns(root, &[*pattern])
                .max_depth(MAX_SEARCH_DEPTH)
                .build()
            {
                for entry in walker.filter_map(|e| e.ok()) {
                    if let Ok(content) = fs::read_to_string(entry.path()) {
                        if let Ok(uri) = Url::from_file_path(entry.path()) {
                            let file_name = entry
                                .path()
                                .file_name()
                                .map(|n| n.to_string_lossy().to_string())
                                .unwrap_or_else(|| ".env".to_string());
                            if is_capture_file(&file_name) {
                                continue;
                            }
                            self.parse_env_content_into(
                                &content,
                                &uri,
                                &file_name,
                                VariableSource::EnvFile,
                                vars,
                            );
                        }
                    }
                }
            }
        }

        self.load_hurl_config_into(root, named, vars);
    }

    /// Parse .env content and add to VariableInfo map.
    /// Variable names are normalized to SCREAMING_SNAKE_CASE.
    fn parse_env_content_into(
        &self,
        content: &str,
        uri: &Url,
        file_name: &str,
        source: VariableSource,
        vars: &mut HashMap<String, VariableInfo>,
    ) {
        for (line_num, line) in content.lines().enumerate() {
            let Some((key, value)) = dotenv::pair(line) else {
                continue;
            };
            let loc = VariableLocation {
                uri: uri.clone(),
                line: line_num as u32,
                column: 0,
                value: value.to_string(),
                source: source.clone(),
                file_name: file_name.to_string(),
                level: 0,
            };
            vars.entry(key.to_string())
                .or_insert_with(VariableInfo::new)
                .add_source(loc);
        }
    }

    /// Load variables from .hurl/settings.json into VariableInfo map
    fn load_hurl_config_into(
        &self,
        root: &Path,
        named: bool,
        vars: &mut HashMap<String, VariableInfo>,
    ) {
        let config_path = root.join(".hurl/settings.json");
        if !config_path.exists() {
            return;
        }

        let content = match fs::read_to_string(&config_path) {
            Ok(c) => c,
            Err(_) => return,
        };

        let config: HurlConfig = match jsonc::parse(&content)
            .and_then(|v| serde_json::from_value(v).map_err(|e| e.to_string()))
        {
            Ok(c) => c,
            Err(e) => {
                log(&format!("Failed to parse .hurl/settings.json: {}", e));
                return;
            }
        };

        let config_uri = match Url::from_file_path(&config_path) {
            Ok(u) => u,
            Err(_) => return,
        };

        // Find line numbers for variables in the config file
        let lines: Vec<&str> = content.lines().collect();

        // Load inline variables from [variables] section
        for (key, value) in &config.variables.inline {
            // Skip reserved keys
            if key == "files" || key == "secrets" || key == "secrets_file" || key == "secretsFile" {
                continue;
            }

            let value_str = match value {
                serde_json::Value::String(s) => s.clone(),
                serde_json::Value::Number(n) => n.to_string(),
                serde_json::Value::Bool(b) => b.to_string(),
                _ => continue,
            };

            // Find the line number for this variable
            let mut line_num = 0;
            let search_key = format!("\"{}\"", key);

            for (i, line) in lines.iter().enumerate() {
                if line.contains(&search_key) && line.contains(':') {
                    line_num = i as u32;
                    break;
                }
            }

            let loc = VariableLocation {
                uri: config_uri.clone(),
                line: line_num,
                column: 0,
                value: value_str,
                source: VariableSource::HurlConfig,
                file_name: "settings.json".to_string(),
                level: 0,
            };
            vars.entry(key.clone())
                .or_insert_with(VariableInfo::new)
                .add_source(loc);
        }

        // Load secrets from [variables.secrets] section (masked values)
        for (key, value) in &config.variables.secrets {
            // We only care that the variable name exists for completions/hover/no-undefined-warning.
            // The actual secret value is masked.
            let _value_valid = matches!(
                value,
                serde_json::Value::String(_)
                    | serde_json::Value::Number(_)
                    | serde_json::Value::Bool(_)
            );
            if !_value_valid {
                continue;
            }

            let mut line_num = 0;
            let search_key = format!("\"{}\"", key);
            let mut in_secrets = false;
            for (i, line) in lines.iter().enumerate() {
                if line.contains("\"secrets\"") {
                    in_secrets = true;
                }
                if in_secrets && line.contains(&search_key) && line.contains(':') {
                    line_num = i as u32;
                    break;
                }
            }

            let loc = VariableLocation {
                uri: config_uri.clone(),
                line: line_num,
                column: 0,
                value: "<secret>".to_string(),
                source: VariableSource::HurlConfigSecret,
                file_name: "settings.json".to_string(),
                level: 0,
            };
            vars.entry(key.clone())
                .or_insert_with(VariableInfo::new)
                .add_source(loc);
        }

        // Secrets each user stores outside the repo: only their names are in settings.json.
        for name in &config.variables.required_secrets {
            let search_key = format!("\"{}\"", name);
            let line_num = lines
                .iter()
                .position(|l| l.contains(&search_key))
                .unwrap_or(0) as u32;
            let loc = VariableLocation {
                uri: config_uri.clone(),
                line: line_num,
                column: 0,
                value: "<secret>".to_string(),
                source: VariableSource::HurlConfigSecret,
                file_name: "settings.json".to_string(),
                level: 0,
            };
            vars.entry(name.clone())
                .or_insert_with(VariableInfo::new)
                .add_source(loc);
        }

        // Load secrets from secrets_file (if specified)
        if let Some(ref secrets_file) = config.variables.secrets_file {
            let full_path = if secrets_file.is_absolute() {
                secrets_file.clone()
            } else {
                root.join(secrets_file)
            };

            if let Ok(file_content) = fs::read_to_string(&full_path) {
                if let Ok(file_uri) = Url::from_file_path(&full_path) {
                    let var_file_name = full_path
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| "secrets".to_string());
                    // Parse secrets file as .env format but mask all values
                    for (i, line) in file_content.lines().enumerate() {
                        if let Some((name, _)) = dotenv::pair(line) {
                            let loc = VariableLocation {
                                uri: file_uri.clone(),
                                line: i as u32,
                                column: 0,
                                value: "<secret>".to_string(),
                                source: VariableSource::HurlConfigSecret,
                                file_name: var_file_name.clone(),
                                level: 0,
                            };
                            vars.entry(name.to_string())
                                .or_insert_with(VariableInfo::new)
                                .add_source(loc);
                        }
                    }
                }
            }
        }

        // Load variables from files specified in variables.files = [...]
        for file_path in config.variables.files.iter().filter(|_| named) {
            let full_path = if file_path.is_absolute() {
                file_path.clone()
            } else {
                root.join(file_path)
            };

            if let Ok(file_content) = fs::read_to_string(&full_path) {
                if let Ok(file_uri) = Url::from_file_path(&full_path) {
                    let var_file_name = full_path
                        .file_name()
                        .map(|n| n.to_string_lossy().to_string())
                        .unwrap_or_else(|| "variables".to_string());
                    self.parse_env_content_into(
                        &file_content,
                        &file_uri,
                        &var_file_name,
                        VariableSource::HurlConfigFile,
                        vars,
                    );
                }
            }
        }

        // Store profile names and load profile variables for this workspace
        let profile_names: Vec<String> = config.profiles.keys().cloned().collect();
        if !profile_names.is_empty() {
            log(&format!("Found profiles: {:?}", profile_names));
            self.profiles
                .insert(root.to_string_lossy().to_string(), profile_names);
        }

        // Load variables from all profiles (lower priority than inline vars)
        // This ensures completions/hover/no-undefined-warning work regardless of active profile
        let mut profile_var_count = 0usize;
        for (profile_name, profile_config) in &config.profiles {
            for (key, value) in &profile_config.variables {
                let value_str = match value {
                    serde_json::Value::String(s) => s.clone(),
                    serde_json::Value::Number(n) => n.to_string(),
                    serde_json::Value::Bool(b) => b.to_string(),
                    _ => continue,
                };

                // Find line number for this profile variable
                let mut line_num = 0;
                let search_key = format!("\"{}\"", key);
                let profile_search = format!("\"{}\"", profile_name);
                let mut in_profile = false;
                for (i, line) in lines.iter().enumerate() {
                    if line.contains(&profile_search) {
                        in_profile = true;
                    }
                    if in_profile && line.contains(&search_key) && line.contains(':') {
                        line_num = i as u32;
                        break;
                    }
                }

                let loc = VariableLocation {
                    uri: config_uri.clone(),
                    line: line_num,
                    column: 0,
                    value: value_str,
                    source: VariableSource::HurlConfigProfile(profile_name.clone()),
                    file_name: format!("settings.json [profile: {}]", profile_name),
                    level: 0,
                };
                vars.entry(key.clone())
                    .or_insert_with(VariableInfo::new)
                    .add_source(loc);
                profile_var_count += 1;
            }
        }

        let secret_count = config.variables.secrets.len();
        log(&format!(
            "Loaded {} inline + {} secret + {} profile variables from hurl.config",
            config.variables.inline.len(),
            secret_count,
            profile_var_count,
        ));
    }

    /// Extract variables from [Options] and [Captures] sections in .hurl files
    fn extract_hurl_variables_into(
        &self,
        content: &str,
        uri: &Url,
        file_name: &str,
        vars: &mut HashMap<String, VariableInfo>,
    ) {
        let mut in_options = false;
        let mut in_captures = false;

        let lines: Vec<&str> = content.lines().collect();
        let outside = outside_bodies(&lines);
        for (line_num, &line) in lines.iter().enumerate().filter(|(i, _)| outside[*i]) {
            let trimmed = line.trim();

            if trimmed == "[Options]" {
                in_options = true;
                in_captures = false;
                continue;
            } else if trimmed == "[Captures]" {
                in_captures = true;
                in_options = false;
                continue;
            } else if trimmed.starts_with('[') || begins_request(line) {
                in_options = false;
                in_captures = false;
                continue;
            }

            if in_options && trimmed.starts_with("variable:") {
                if let Some(var_def) = trimmed.strip_prefix("variable:") {
                    let var_def = var_def.trim();
                    if let Some(eq_pos) = var_def.find('=') {
                        let key = var_def[..eq_pos].trim().to_string();
                        let value = var_def[eq_pos + 1..].trim().to_string();
                        if !key.is_empty() {
                            let loc = VariableLocation {
                                uri: uri.clone(),
                                line: line_num as u32,
                                column: line.find("variable:").unwrap_or(0) as u32,
                                value,
                                source: VariableSource::HurlOption,
                                file_name: file_name.to_string(),
                                level: 0,
                            };
                            vars.entry(key)
                                .or_insert_with(VariableInfo::new)
                                .add_source(loc);
                        }
                    }
                }
            }

            if in_captures && trimmed.contains(':') && !trimmed.starts_with('#') {
                if let Some(colon_pos) = trimmed.find(':') {
                    let var_name = trimmed[..colon_pos].trim();
                    if Self::is_valid_variable_name(var_name) {
                        let loc = VariableLocation {
                            uri: uri.clone(),
                            line: line_num as u32,
                            column: (line.len() - line.trim_start().len()) as u32,
                            value: "<captured>".to_string(),
                            source: VariableSource::HurlCapture,
                            file_name: file_name.to_string(),
                            level: 0,
                        };
                        vars.entry(var_name.to_string())
                            .or_insert_with(VariableInfo::new)
                            .add_source(loc);
                    }
                }
            }
        }
    }

    pub(crate) fn is_valid_variable_name(name: &str) -> bool {
        !name.is_empty()
            && name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
            && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
    }

    /// Generate a detail string for variable completion items
    pub(crate) fn format_var_detail(var_info: &VariableInfo) -> String {
        let var_loc = match var_info.effective() {
            Some(loc) => loc,
            None => return "unknown".to_string(),
        };

        let source = var_loc.source.display();

        if var_loc.value == "<captured>" {
            format!("({}) [{}]", source, var_loc.file_name)
        } else if var_loc.value.len() > 30 {
            let truncated = Self::truncate_str(&var_loc.value, 27);
            format!("{}... ({}) [{}]", truncated, source, var_loc.file_name)
        } else {
            format!("{} ({}) [{}]", var_loc.value, source, var_loc.file_name)
        }
    }

    /// Safely truncate a string to at most `max_chars` characters (not bytes).
    pub(crate) fn truncate_str(s: &str, max_chars: usize) -> &str {
        match s.char_indices().nth(max_chars) {
            Some((idx, _)) => &s[..idx],
            None => s,
        }
    }

    /// Reloads the variables of `level` and of every project below it (they inherit its
    /// values), then checks their open files again, so warnings and hovers follow.
    pub(crate) async fn variables_changed(&self, level: &Path) {
        let mut roots: Vec<PathBuf> = self
            .variables
            .iter()
            .map(|e| PathBuf::from(e.key()))
            .filter(|r| r.starts_with(level))
            .collect();
        if !roots.iter().any(|r| r == level) {
            roots.push(level.to_path_buf());
        }
        for root in &roots {
            self.refresh_variables(root).await;
        }
        // Collect first: no map guard may be held across an await.
        let open: Vec<(Url, String)> = self
            .documents
            .iter()
            .filter_map(|d| {
                let uri = Url::parse(d.key()).ok()?;
                (uri.path().ends_with(".hurl")
                    && self
                        .get_workspace_root(&uri)
                        .is_some_and(|r| roots.contains(&r)))
                .then(|| (uri, d.value().clone()))
            })
            .collect();
        for (uri, content) in open {
            self.publish_diagnostics(&uri, &content).await;
        }
    }

    /// `hurl/activeProfile` notification: the client selected another profile (or none)
    /// for the project at `root`.
    pub async fn active_profile(&self, params: ActiveProfileParams) {
        let root = PathBuf::from(&params.root);
        match params.profile.filter(|p| !p.is_empty()) {
            Some(p) => {
                self.active_profiles.insert(root_key(&root), p);
            }
            None => {
                self.active_profiles.remove(&root_key(&root));
            }
        }
        self.variables_changed(&root).await;
    }

    pub(crate) async fn refresh_variables(&self, workspace_root: &Path) {
        let root_str = workspace_root.to_string_lossy().to_string();
        let vars = self.load_all_variables(workspace_root);
        log(&format!(
            "Loaded {} variables from workspace: {}",
            vars.len(),
            vars.keys().take(10).cloned().collect::<Vec<_>>().join(", ")
        ));
        self.variables.insert(root_str, vars);
    }

    pub(crate) async fn get_variables(&self, uri: &Url) -> HashMap<String, VariableInfo> {
        let workspace_root = match self.get_workspace_root(uri) {
            Some(root) => root,
            None => return HashMap::new(),
        };

        let root_str = workspace_root.to_string_lossy().to_string();

        if let Some(vars) = self.variables.get(&root_str) {
            return vars.clone();
        }

        self.refresh_variables(&workspace_root).await;
        self.variables
            .get(&root_str)
            .map(|v| v.clone())
            .unwrap_or_default()
    }

    /// Every variable the project sees, as hover and completion resolve them: for each,
    /// all its sources (highest first: index 0 is the value runs use) with their level.
    /// Also the levels themselves, nearest first, and the selected profile. Secrets are
    /// masked. Editors draw their variables view from it (Neovim's `:Hurl variables`).
    pub async fn variables_request(
        &self,
        params: VariablesParams,
    ) -> tower_lsp::jsonrpc::Result<serde_json::Value> {
        let root = PathBuf::from(&params.root);
        let chain: Vec<PathBuf> = project_levels(&root).into_iter().map(|l| l.dir).collect();
        let vars = self.load_all_variables(&root);
        let mut names: Vec<&String> = vars.keys().collect();
        names.sort_by_key(|n| n.to_lowercase());
        let kind = |s: &VariableSource| match s {
            VariableSource::System => "system",
            VariableSource::EnvFile => "env",
            VariableSource::EnvCache => "cache",
            VariableSource::HurlConfigFile => "file",
            VariableSource::HurlConfigProfile(_) => "profile",
            VariableSource::SelectedProfile(_) => "selected-profile",
            VariableSource::HurlConfig => "settings",
            VariableSource::HurlConfigSecret => "secret",
            VariableSource::HurlOption => "option",
            VariableSource::HurlCapture => "capture",
        };
        let list: Vec<serde_json::Value> = names
            .into_iter()
            .map(|name| {
                let sources: Vec<serde_json::Value> = vars[name]
                    .all_sources()
                    .iter()
                    .map(|l| {
                        let secret = l.source == VariableSource::HurlConfigSecret;
                        serde_json::json!({
                            "source": l.source.display(),
                            "kind": kind(&l.source),
                            "file": l.uri.to_file_path().ok().map(|p| p.to_string_lossy().to_string()),
                            "fileName": l.file_name,
                            "line": l.line,
                            "value": if secret { "••••••".to_string() } else { l.value.clone() },
                            "secret": secret,
                            "dir": (l.level > 0).then(|| chain.get(l.level - 1)).flatten()
                                .map(|d| d.to_string_lossy().to_string()),
                        })
                    })
                    .collect();
                serde_json::json!({ "name": name, "sources": sources })
            })
            .collect();
        let mut levels: Vec<String> = chain
            .iter()
            .map(|d| d.to_string_lossy().to_string())
            .collect();
        levels.reverse();
        Ok(serde_json::json!({
            "root": params.root,
            "levels": levels,
            "profile": self.active_profiles.get(&root_key(&root)).map(|p| p.clone()),
            "variables": list,
        }))
    }

    /// Formats hover text for a variable showing precedence information.
    pub(crate) fn format_variable_hover(&self, var_name: &str, var_info: &VariableInfo) -> String {
        let effective = match var_info.effective() {
            Some(e) => e,
            None => return format!("**{}**\n\n_No value found_", var_name),
        };

        let mut hover = String::new();

        // Header with variable name
        hover.push_str(&format!("**{}**\n\n", var_name));

        // Effective value
        if effective.value == "<captured>" {
            hover.push_str("_Captured variable_ (value set at runtime)\n\n");
        } else {
            hover.push_str(&format!("```\n{}\n```\n\n", effective.value));
        }

        // Source info
        hover.push_str(&format!(
            "**Source:** {} (`{}`)\n\n",
            effective.source.display(),
            effective.file_name
        ));

        // Show precedence if there are multiple sources
        let all_sources = var_info.all_sources();
        if all_sources.len() > 1 {
            hover.push_str("---\n\n**Precedence** (highest → lowest):\n\n");

            for (i, loc) in all_sources.iter().enumerate() {
                let value_preview = if loc.value == "<captured>" {
                    "_runtime_".to_string()
                } else if loc.value.len() > 30 {
                    format!("`{}...`", Self::truncate_str(&loc.value, 30))
                } else {
                    format!("`{}`", loc.value)
                };

                let marker = if i == 0 { "→" } else { " " };
                let effective_marker = if i == 0 { " ✓" } else { "" };

                hover.push_str(&format!(
                    "{} **{}** in `{}`: {}{}\n\n",
                    marker,
                    loc.source.display(),
                    loc.file_name,
                    value_preview,
                    effective_marker
                ));
            }
        }

        hover
    }
}

#[cfg(test)]
mod tests;
