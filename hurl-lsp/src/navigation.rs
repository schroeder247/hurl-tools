//! Go to definition, and find references.

use crate::context::{
    find_current_entry_method, find_current_entry_url, get_json_property_key_at_position,
    is_in_json_body,
};
use crate::text::byte_col;
use crate::variables::{root_key, MAX_SEARCH_DEPTH};
use crate::{log, script_hooks, HurlLanguageServer};
use globwalk::GlobWalkerBuilder;
use hurl_project::profile_files::capture_file;
use std::fs;
use tower_lsp::jsonrpc::Result;
use tower_lsp::lsp_types::*;

impl HurlLanguageServer {
    /// Get variable name at cursor position in a .env file
    pub(crate) async fn get_env_variable_at_position(
        &self,
        uri: &Url,
        position: Position,
    ) -> Option<String> {
        let path = uri.to_file_path().ok()?;
        let content = fs::read_to_string(&path).ok()?;
        let lines: Vec<&str> = content.lines().collect();
        let line = lines.get(position.line as usize)?;

        // .env format: KEY=value, or export KEY=value
        if let Some(eq_pos) = line.find('=') {
            let key = line[..eq_pos].trim();
            let key = key.strip_prefix("export ").map_or(key, str::trim_start);
            // Check if cursor is on the key
            if byte_col(line, position.character) <= eq_pos && !key.is_empty() {
                return Some(key.to_string());
            }
        }
        None
    }

    /// Get variable name at cursor position in hurl.config [variables] section
    async fn get_config_variable_at_position(
        &self,
        uri: &Url,
        position: Position,
    ) -> Option<String> {
        let path = uri.to_file_path().ok()?;
        let content = fs::read_to_string(&path).ok()?;
        let lines: Vec<&str> = content.lines().collect();
        let line = lines.get(position.line as usize)?;
        let trimmed = line.trim();

        // Check if we're in [variables] section
        let mut in_variables = false;
        for i in 0..=position.line as usize {
            let l = lines.get(i).unwrap_or(&"").trim();
            if l.starts_with('[') {
                in_variables = l == "[variables]";
            }
        }

        if !in_variables {
            return None;
        }

        // TOML format: key = "value" or key = value
        if let Some(eq_pos) = trimmed.find('=') {
            let key = trimmed[..eq_pos].trim();
            // Skip reserved keys
            if key != "files" && key != "secrets" && key != "secrets_file" && !key.is_empty() {
                return Some(key.to_string());
            }
        }
        None
    }

    pub(crate) async fn definition_at(
        &self,
        params: GotoDefinitionParams,
    ) -> Result<Option<GotoDefinitionResponse>> {
        let uri = &params.text_document_position_params.text_document.uri;

        if !uri.path().ends_with(".hurl") {
            return Ok(None);
        }

        let uri_str = uri.to_string();
        let content = match self.documents.get(&uri_str) {
            Some(c) => c.clone(),
            None => return Ok(None),
        };

        let position = params.text_document_position_params.position;
        let lines: Vec<&str> = content.lines().collect();
        let line = lines.get(position.line as usize).unwrap_or(&"");
        let col = position.character as usize;

        // A hook comment's script: go to its exported hook function.
        if let Some(root) = self.get_workspace_root(uri) {
            if let Some(location) =
                script_hooks::definition(line, col as u32, &root.join(script_hooks::SCRIPTS_DIR))
            {
                return Ok(Some(GotoDefinitionResponse::Scalar(location)));
            }
        }

        // Check for file path (file,path; syntax)
        if let Some((file_path, _, _)) = Self::get_file_path_at_position(line, col) {
            if let Some(file_root) = self.file_root_for(uri) {
                let full_path = file_root.join(&file_path);
                if full_path.exists() {
                    if let Ok(file_uri) = Url::from_file_path(&full_path) {
                        let location = Location {
                            uri: file_uri,
                            range: Range {
                                start: Position {
                                    line: 0,
                                    character: 0,
                                },
                                end: Position {
                                    line: 0,
                                    character: 0,
                                },
                            },
                        };
                        return Ok(Some(GotoDefinitionResponse::Scalar(location)));
                    }
                }
            }
        }

        // Go-to-definition for JSON body property keys -> schema file
        if is_in_json_body(&lines, position.line as usize) {
            if let Some((key_name, _, _)) = get_json_property_key_at_position(line, col) {
                if let Some(workspace_root) = self.get_workspace_root(uri) {
                    let root_key = workspace_root.to_string_lossy().to_string();
                    let schemas = self
                        .schemas
                        .entry(root_key.clone())
                        .or_insert_with(|| self.load_schemas(&workspace_root));

                    if let Some(entry_url) = find_current_entry_url(&lines, position.line as usize)
                    {
                        let entry_method =
                            find_current_entry_method(&lines, position.line as usize);
                        if let Some(schema) = self.find_schema(
                            &schemas.request_schemas,
                            &entry_url,
                            Some("application/json"),
                            entry_method.as_deref(),
                        ) {
                            if let Some(props) = schema
                                .schema_json
                                .get("properties")
                                .and_then(|v| v.as_object())
                            {
                                if props.contains_key(&key_name) {
                                    let target_line =
                                        Self::find_property_line_in_schema(&schema.path, &key_name)
                                            .unwrap_or(0);
                                    if let Ok(schema_uri) = Url::from_file_path(&schema.path) {
                                        let location = Location {
                                            uri: schema_uri,
                                            range: Range {
                                                start: Position {
                                                    line: target_line,
                                                    character: 0,
                                                },
                                                end: Position {
                                                    line: target_line,
                                                    character: 0,
                                                },
                                            },
                                        };
                                        return Ok(Some(GotoDefinitionResponse::Scalar(location)));
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        // Check for variable
        let var_name = match self.get_variable_at_position(&content, position) {
            Some(name) => name,
            None => return Ok(None),
        };

        let vars = self.get_variables(uri).await;
        let var_info = match vars.get(&var_name) {
            Some(v) => v,
            None => return Ok(None),
        };

        let var_loc = match var_info.effective() {
            Some(v) => v,
            None => return Ok(None),
        };

        let location = Location {
            uri: var_loc.uri.clone(),
            range: Range {
                start: Position {
                    line: var_loc.line,
                    character: var_loc.column,
                },
                end: Position {
                    line: var_loc.line,
                    character: var_loc.column + var_name.len() as u32,
                },
            },
        };

        Ok(Some(GotoDefinitionResponse::Scalar(location)))
    }

    pub(crate) async fn references_at(
        &self,
        params: ReferenceParams,
    ) -> Result<Option<Vec<Location>>> {
        let uri = &params.text_document_position.text_document.uri;
        let position = params.text_document_position.position;
        log(&format!(
            "references request: {} line {} char {}",
            uri.path(),
            position.line,
            position.character
        ));

        // Get variable name at cursor position
        let var_name = if uri.path().ends_with(".hurl") {
            // In .hurl file - check if on a variable usage
            let uri_str = uri.to_string();
            let content = match self.documents.get(&uri_str) {
                Some(c) => c.clone(),
                None => return Ok(None),
            };
            self.get_variable_at_position(&content, position)
        } else if uri.path().ends_with(".env") || uri.path().contains(".env.") {
            // In .env file - get variable name from definition
            self.get_env_variable_at_position(uri, position).await
        } else if uri.path().ends_with("hurl.config") {
            // In hurl.config - get variable name from [variables] section
            self.get_config_variable_at_position(uri, position).await
        } else {
            None
        };

        let var_name = match var_name {
            Some(name) => name,
            None => return Ok(None),
        };

        // Find all references to this variable in .hurl files
        let mut locations = Vec::new();

        // Get workspace root
        let workspace_root = match self.get_workspace_root(uri) {
            Some(root) => root,
            None => return Ok(None),
        };

        // Also include the definition location if requested
        if params.context.include_declaration {
            let vars = self.get_variables(uri).await;
            if let Some(var_info) = vars.get(&var_name) {
                if let Some(var_loc) = var_info.effective() {
                    locations.push(Location {
                        uri: var_loc.uri.clone(),
                        range: Range {
                            start: Position {
                                line: var_loc.line,
                                character: var_loc.column,
                            },
                            end: Position {
                                line: var_loc.line,
                                character: var_loc.column + var_name.len() as u32,
                            },
                        },
                    });
                }
            }
        }

        // Search all .hurl files for usages of {{var_name}}
        let pattern = format!("{{{{{}}}}}", var_name);
        if let Ok(walker) = GlobWalkerBuilder::from_patterns(&workspace_root, &["**/*.hurl"])
            .max_depth(MAX_SEARCH_DEPTH)
            .build()
        {
            for entry in walker.filter_map(|e| e.ok()) {
                if let Ok(content) = fs::read_to_string(entry.path()) {
                    if let Ok(file_uri) = Url::from_file_path(entry.path()) {
                        // Find all occurrences of {{var_name}} in this file
                        for (line_num, line) in content.lines().enumerate() {
                            let mut search_start = 0;
                            while let Some(pos) = line[search_start..].find(&pattern) {
                                let col = search_start + pos;
                                locations.push(Location {
                                    uri: file_uri.clone(),
                                    range: Range {
                                        start: Position {
                                            line: line_num as u32,
                                            character: col as u32,
                                        },
                                        end: Position {
                                            line: line_num as u32,
                                            character: (col + pattern.len()) as u32,
                                        },
                                    },
                                });
                                search_start = col + pattern.len();
                            }
                        }
                    }
                }
            }
        }

        // Also search the captures that runs with the selected profile kept
        let profile = self
            .active_profiles
            .get(&root_key(&workspace_root))
            .map(|p| p.value().clone());
        let cache_path = capture_file(&workspace_root, profile.as_deref());
        if cache_path.exists() {
            if let Ok(content) = fs::read_to_string(&cache_path) {
                if let Ok(file_uri) = Url::from_file_path(&cache_path) {
                    // Look for VAR_NAME= at start of line
                    let var_pattern = format!("{}=", var_name);
                    for (line_num, line) in content.lines().enumerate() {
                        if line.starts_with(&var_pattern) {
                            locations.push(Location {
                                uri: file_uri.clone(),
                                range: Range {
                                    start: Position {
                                        line: line_num as u32,
                                        character: 0,
                                    },
                                    end: Position {
                                        line: line_num as u32,
                                        character: var_name.len() as u32,
                                    },
                                },
                            });
                        }
                    }
                }
            }
        }

        if locations.is_empty() {
            Ok(None)
        } else {
            Ok(Some(locations))
        }
    }
}
