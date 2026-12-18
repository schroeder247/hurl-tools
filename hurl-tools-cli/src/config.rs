//! Configuration loading shared between commands.
//!
//! Minimal config loading that supports both JSON and TOML formats.
//! Only deserializes fields needed by the CLI tools.

use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::HashMap;
use std::fs;
use std::path::PathBuf;

/// Config file name.
static CONFIG_FILE: &str = ".hurl/settings.json";

/// Minimal configuration - only fields needed by CLI tools.
#[derive(Debug, Default, Deserialize)]
pub struct HurlConfig {
    #[serde(default)]
    pub profiles: HashMap<String, ProfileConfig>,
}

/// Profile-specific configuration.
#[derive(Debug, Default, Deserialize)]
pub struct ProfileConfig {
    #[serde(default)]
    pub variables: HashMap<String, serde_json::Value>,
    #[serde(default)]
    pub insecure: bool,
    #[allow(dead_code)]
    pub retry: Option<i32>,
    #[serde(default)]
    #[allow(dead_code)]
    pub output: HashMap<String, serde_json::Value>,
}

impl HurlConfig {
    /// Loads configuration from discovered config file.
    pub fn load() -> Result<Self> {
        let config_path = Self::find_config()?;

        match config_path {
            Some(path) => {
                let content = fs::read_to_string(&path)
                    .with_context(|| format!("Failed to read config: {}", path.display()))?;

                if path.extension().is_some_and(|e| e == "json") {
                    hurl_runner::jsonc::parse_into(&content)
                        .with_context(|| format!("Failed to parse JSON config: {}", path.display()))
                } else {
                    let toml_value: toml::Value = toml::from_str(&content).with_context(|| {
                        format!("Failed to parse TOML config: {}", path.display())
                    })?;

                    let json_value = toml_to_json(toml_value);
                    serde_json::from_value(json_value).with_context(|| {
                        format!("Failed to convert TOML config: {}", path.display())
                    })
                }
            }
            None => Ok(Self::default()),
        }
    }

    /// Searches for a config file in current and parent directories.
    fn find_config() -> Result<Option<PathBuf>> {
        let mut current = std::env::current_dir()?;
        loop {
            let config_path = current.join(CONFIG_FILE);
            if config_path.exists() {
                return Ok(Some(config_path));
            }
            if !current.pop() {
                break;
            }
        }
        Ok(None)
    }
}

/// Converts a TOML value to a JSON value.
fn toml_to_json(toml: toml::Value) -> serde_json::Value {
    match toml {
        toml::Value::String(s) => serde_json::Value::String(s),
        toml::Value::Integer(i) => serde_json::json!(i),
        toml::Value::Float(f) => serde_json::json!(f),
        toml::Value::Boolean(b) => serde_json::Value::Bool(b),
        toml::Value::Datetime(d) => serde_json::Value::String(d.to_string()),
        toml::Value::Array(arr) => {
            serde_json::Value::Array(arr.into_iter().map(toml_to_json).collect())
        }
        toml::Value::Table(table) => {
            let mut map = serde_json::Map::new();
            for (k, v) in table {
                map.insert(k, toml_to_json(v));
            }
            serde_json::Value::Object(map)
        }
    }
}

#[cfg(test)]
mod tests {
    //! Regression test suite. Do not modify existing tests — only add new ones for new features.

    use super::*;
    use serde_json::json;

    #[test]
    fn toml_to_json_string() {
        let result = toml_to_json(toml::Value::String("hello".into()));
        assert_eq!(result, json!("hello"));
    }

    #[test]
    fn toml_to_json_integer() {
        let result = toml_to_json(toml::Value::Integer(42));
        assert_eq!(result, json!(42));
    }

    #[test]
    fn toml_to_json_float() {
        let result = toml_to_json(toml::Value::Float(2.5));
        assert_eq!(result, json!(2.5));
    }

    #[test]
    fn toml_to_json_boolean() {
        let result = toml_to_json(toml::Value::Boolean(true));
        assert_eq!(result, json!(true));
    }

    #[test]
    fn toml_to_json_array() {
        let result = toml_to_json(toml::Value::Array(vec![
            toml::Value::Integer(1),
            toml::Value::Integer(2),
        ]));
        assert_eq!(result, json!([1, 2]));
    }

    #[test]
    fn toml_to_json_table() {
        let mut table = toml::map::Map::new();
        table.insert("name".into(), toml::Value::String("alice".into()));
        table.insert("age".into(), toml::Value::Integer(30));
        table.insert("active".into(), toml::Value::Boolean(true));
        let result = toml_to_json(toml::Value::Table(table));
        assert_eq!(result, json!({"name": "alice", "age": 30, "active": true}));
    }

    #[test]
    fn toml_to_json_nested_table() {
        let mut inner = toml::map::Map::new();
        inner.insert("key".into(), toml::Value::String("value".into()));
        let mut outer = toml::map::Map::new();
        outer.insert("nested".into(), toml::Value::Table(inner));
        outer.insert("top".into(), toml::Value::Integer(1));
        let result = toml_to_json(toml::Value::Table(outer));
        assert_eq!(result, json!({"nested": {"key": "value"}, "top": 1}));
    }

    #[test]
    fn config_load_valid_json() {
        let json =
            r#"{"profiles":{"dev":{"variables":{"host":"http://localhost"},"insecure":true}}}"#;
        let config: HurlConfig = serde_json::from_str(json).unwrap();
        assert_eq!(config.profiles.len(), 1);
        assert!(config.profiles.contains_key("dev"));
        assert!(config.profiles["dev"].insecure);
    }

    #[test]
    fn config_load_empty_json() {
        let json = "{}";
        let config: HurlConfig = serde_json::from_str(json).unwrap();
        assert!(config.profiles.is_empty());
    }

    #[test]
    fn config_load_invalid_json() {
        let result = serde_json::from_str::<HurlConfig>("not json");
        assert!(result.is_err());
    }
}
