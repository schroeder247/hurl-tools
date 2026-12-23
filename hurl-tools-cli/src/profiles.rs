//! Profile listing command.

use anyhow::{Context, Result};
use hurl_project::levels;
use serde_json::Value;

/// List the profiles of the project in the current folder, with those of the workspace.
pub fn list_profiles() -> Result<()> {
    let dir = std::env::current_dir().context("finding the current folder")?;
    let (settings, _) = levels::project_settings(&dir)?;
    let mut profiles: Vec<(&String, &Value)> = settings["profiles"]
        .as_object()
        .into_iter()
        .flatten()
        .collect();
    profiles.sort_by_key(|(name, _)| *name);

    if profiles.is_empty() {
        println!("No profiles defined.");
        println!("\nTo add profiles, create .hurl/settings.json with:");
        println!(
            r#"{{
  "profiles": {{
    "dev": {{
      "variables": {{ "host": "http://localhost:3000" }}
    }},
    "prod": {{
      "variables": {{ "host": "https://api.example.com" }}
    }}
  }}
}}"#
        );
        return Ok(());
    }

    println!("Available profiles:\n");
    for (name, profile) in profiles {
        println!("  {}", describe(name, profile));
    }

    println!("\nUsage: hurl-tools run --profile <name> <file.hurl>");

    Ok(())
}

/// A profile on one line: its name, its variables and whether it skips TLS checks.
fn describe(name: &str, profile: &Value) -> String {
    let mut out = name.to_string();
    let variables = profile["variables"].as_object();
    let mut names: Vec<&str> = variables
        .into_iter()
        .flatten()
        .map(|(k, _)| k.as_str())
        .collect();
    names.sort_unstable();
    if !names.is_empty() {
        out.push_str(&format!(" (variables: {})", names.join(", ")));
    }
    if profile["insecure"] == true {
        out.push_str(" [insecure]");
    }
    out
}

#[cfg(test)]
mod tests {
    //! Regression test suite. Do not modify existing tests — only add new ones for new features.

    use super::*;
    use serde_json::json;

    #[test]
    fn a_profile_on_one_line() {
        let dev = json!({"variables": {"user": "a", "host": "b"}, "insecure": true});
        assert_eq!(
            describe("dev", &dev),
            "dev (variables: host, user) [insecure]"
        );
        assert_eq!(describe("prod", &json!({"insecure": false})), "prod");
    }
}
